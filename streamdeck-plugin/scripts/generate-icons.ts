import { deflateSync } from "node:zlib";
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { arrowPoints, GLYPH, monoGlyphSvg, PALETTE, type Point } from "../src/glyph";
import { keyImageSvg, monoUploadSvg, uploadKeySvg } from "../src/key-image";

const SAMPLES = 6;
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "com.hindsight.replay.sdPlugin");

type Rgb = [number, number, number];

function hexToRgb(hex: string): Rgb {
	const value = Number.parseInt(hex.slice(1), 16);
	return [(value >> 16) & 255, (value >> 8) & 255, value & 255];
}

const PLATE = hexToRgb(PALETTE.plate);
const INK = hexToRgb(PALETTE.ink);
const ACCENT = hexToRgb(PALETTE.accent);

function sign(p: Point, a: Point, b: Point): number {
	return (p.x - b.x) * (a.y - b.y) - (a.x - b.x) * (p.y - b.y);
}

function inTriangle(p: Point, [a, b, c]: [Point, Point, Point]): boolean {
	const d1 = sign(p, a, b);
	const d2 = sign(p, b, c);
	const d3 = sign(p, c, a);
	const hasNegative = d1 < 0 || d2 < 0 || d3 < 0;
	const hasPositive = d1 > 0 || d2 > 0 || d3 > 0;
	return !(hasNegative && hasPositive);
}

function inPlate(x: number, y: number): boolean {
	const corner = GLYPH.plateCorner;
	const cx = Math.min(Math.max(x, corner), 1 - corner);
	const cy = Math.min(Math.max(y, corner), 1 - corner);
	return Math.hypot(x - cx, y - cy) <= corner;
}

function inGap(deg: number): boolean {
	return deg > GLYPH.gapStartDeg && deg < GLYPH.gapEndDeg;
}

const ARROW = arrowPoints(0, 0, 1);

function shade(x: number, y: number): Rgb {
	const sx = (x - 0.5) / GLYPH.boxRatio;
	const sy = (y - 0.5) / GLYPH.boxRatio;
	const radius = Math.hypot(sx, sy);
	if (radius <= GLYPH.dotRadius) {
		return ACCENT;
	}
	const deg = (((Math.atan2(-sy, sx) * 180) / Math.PI) + 360) % 360;
	const onRing = Math.abs(radius - GLYPH.ringRadius) <= GLYPH.ringStroke / 2 && !inGap(deg);
	if (onRing || inTriangle({ x: sx, y: sy }, ARROW)) {
		return INK;
	}
	return PLATE;
}

function renderPlate(size: number): Uint8Array {
	const pixels = new Uint8Array(size * size * 4);
	const total = SAMPLES * SAMPLES;
	for (let py = 0; py < size; py++) {
		for (let px = 0; px < size; px++) {
			let covered = 0;
			const sum: Rgb = [0, 0, 0];
			for (let sy = 0; sy < SAMPLES; sy++) {
				for (let sx = 0; sx < SAMPLES; sx++) {
					const x = (px + (sx + 0.5) / SAMPLES) / size;
					const y = (py + (sy + 0.5) / SAMPLES) / size;
					if (!inPlate(x, y)) {
						continue;
					}
					const color = shade(x, y);
					sum[0] += color[0];
					sum[1] += color[1];
					sum[2] += color[2];
					covered++;
				}
			}
			const offset = (py * size + px) * 4;
			if (covered > 0) {
				pixels[offset] = Math.round(sum[0] / covered);
				pixels[offset + 1] = Math.round(sum[1] / covered);
				pixels[offset + 2] = Math.round(sum[2] / covered);
			}
			pixels[offset + 3] = Math.round((covered / total) * 255);
		}
	}
	return pixels;
}

const CRC_TABLE = Array.from({ length: 256 }, (_, n) => {
	let c = n;
	for (let k = 0; k < 8; k++) {
		c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
	}
	return c >>> 0;
});

function crc32(bytes: Uint8Array): number {
	let c = 0xffffffff;
	for (const byte of bytes) {
		c = CRC_TABLE[(c ^ byte) & 255]! ^ (c >>> 8);
	}
	return (c ^ 0xffffffff) >>> 0;
}

function chunk(type: string, data: Uint8Array): Buffer {
	const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
	const out = Buffer.alloc(body.length + 8);
	out.writeUInt32BE(data.length, 0);
	body.copy(out, 4);
	out.writeUInt32BE(crc32(body), body.length + 4);
	return out;
}

function encodePng(size: number, rgba: Uint8Array): Buffer {
	const header = Buffer.alloc(13);
	header.writeUInt32BE(size, 0);
	header.writeUInt32BE(size, 4);
	header[8] = 8;
	header[9] = 6;
	const stride = size * 4;
	const raw = Buffer.alloc((stride + 1) * size);
	for (let row = 0; row < size; row++) {
		raw[row * (stride + 1)] = 0;
		Buffer.from(rgba.buffer, rgba.byteOffset + row * stride, stride).copy(raw, row * (stride + 1) + 1);
	}
	return Buffer.concat([
		Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
		chunk("IHDR", header),
		chunk("IDAT", deflateSync(raw, { level: 9 })),
		chunk("IEND", Buffer.alloc(0)),
	]);
}

function emit(relative: string, content: string | Buffer): void {
	const target = path.join(root, relative);
	mkdirSync(path.dirname(target), { recursive: true });
	writeFileSync(target, content);
	process.stdout.write(`wrote ${relative}\n`);
}

emit("imgs/plugin/marketplace.png", encodePng(256, renderPlate(256)));
emit("imgs/plugin/marketplace@2x.png", encodePng(512, renderPlate(512)));
emit("imgs/plugin/category-icon.svg", monoGlyphSvg(28, "#FFFFFF"));
emit("imgs/actions/save-clip/icon.svg", monoGlyphSvg(20, "#FFFFFF"));
emit("imgs/actions/save-clip/key.svg", keyImageSvg("normal", 3));
emit("imgs/actions/upload-latest/icon.svg", monoUploadSvg(20, "#FFFFFF"));
emit("imgs/actions/upload-latest/key.svg", uploadKeySvg("normal"));
