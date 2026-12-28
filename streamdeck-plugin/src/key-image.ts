import { glyphSvg, PALETTE } from "./glyph";

export type KeyState = "normal" | "saving" | "disconnected";

const SIZE = 144;
const GLYPH_SCALE = 0.5 * SIZE;
const GLYPH_CENTER_Y = 0.1 * SIZE + GLYPH_SCALE / 2;
const LABEL_BASELINE = 122;
const FONT = "Segoe UI, sans-serif";

type Look = {
	plate: string;
	ring: string;
	dot: string;
	label: string;
};

const LOOKS: Record<KeyState, Look> = {
	normal: { plate: PALETTE.plate, ring: PALETTE.ink, dot: PALETTE.accent, label: PALETTE.text },
	saving: { plate: PALETTE.plate, ring: PALETTE.ink, dot: PALETTE.accent, label: PALETTE.accent },
	disconnected: { plate: PALETTE.plate, ring: PALETTE.dim, dot: PALETTE.dim, label: PALETTE.dim },
};

export function keyLabel(state: KeyState, minutes: number): string {
	return state === "saving" ? "SAVING" : `${minutes} MIN`;
}

export function keyImageSvg(state: KeyState, minutes: number): string {
	const look = LOOKS[state];
	const glyph = glyphSvg(SIZE / 2, GLYPH_CENTER_Y, GLYPH_SCALE, { ring: look.ring, dot: look.dot });
	const label = `<text x="${SIZE / 2}" y="${LABEL_BASELINE}" text-anchor="middle" font-family="${FONT}" font-size="22" font-weight="600" letter-spacing="1.5" fill="${look.label}">${keyLabel(state, minutes)}</text>`;
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${SIZE}" height="${SIZE}" viewBox="0 0 ${SIZE} ${SIZE}"><rect width="${SIZE}" height="${SIZE}" fill="${look.plate}"/>${glyph}${label}</svg>`;
}

export function keyImageUri(state: KeyState, minutes: number): string {
	return `data:image/svg+xml;charset=utf8,${encodeURIComponent(keyImageSvg(state, minutes))}`;
}

export type UploadKeyState = "normal" | "uploading" | "disconnected";

type UploadLook = {
	ink: string;
	head: string;
	label: string;
};

const UPLOAD_LOOKS: Record<UploadKeyState, UploadLook> = {
	normal: { ink: PALETTE.ink, head: PALETTE.accent, label: PALETTE.text },
	uploading: { ink: PALETTE.ink, head: PALETTE.accent, label: PALETTE.accent },
	disconnected: { ink: PALETTE.dim, head: PALETTE.dim, label: PALETTE.dim },
};

function num(value: number): string {
	return String(Math.round(value * 1000) / 1000);
}

export function uploadGlyphSvg(cx: number, cy: number, scale: number, ink: string, head: string): string {
	const shaft = `<rect x="${num(cx - 0.07 * scale)}" y="${num(cy - 0.2 * scale)}" width="${num(0.14 * scale)}" height="${num(0.36 * scale)}" fill="${ink}"/>`;
	const arrow = `<polygon points="${num(cx)} ${num(cy - 0.46 * scale)} ${num(cx - 0.24 * scale)} ${num(cy - 0.16 * scale)} ${num(cx + 0.24 * scale)} ${num(cy - 0.16 * scale)}" fill="${head}"/>`;
	const tray = `<path d="M${num(cx - 0.38 * scale)} ${num(cy + 0.04 * scale)}V${num(cy + 0.36 * scale)}H${num(cx + 0.38 * scale)}V${num(cy + 0.04 * scale)}" fill="none" stroke="${ink}" stroke-width="${num(0.12 * scale)}" stroke-linejoin="round" stroke-linecap="round"/>`;
	return shaft + arrow + tray;
}

export function uploadLabel(state: UploadKeyState): string {
	return state === "uploading" ? "SENDING" : "UPLOAD";
}

export function uploadKeySvg(state: UploadKeyState): string {
	const look = UPLOAD_LOOKS[state];
	const glyph = uploadGlyphSvg(SIZE / 2, GLYPH_CENTER_Y, GLYPH_SCALE, look.ink, look.head);
	const label = `<text x="${SIZE / 2}" y="${LABEL_BASELINE}" text-anchor="middle" font-family="${FONT}" font-size="22" font-weight="600" letter-spacing="1.5" fill="${look.label}">${uploadLabel(state)}</text>`;
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${SIZE}" height="${SIZE}" viewBox="0 0 ${SIZE} ${SIZE}"><rect width="${SIZE}" height="${SIZE}" fill="${PALETTE.plate}"/>${glyph}${label}</svg>`;
}

export function uploadKeyUri(state: UploadKeyState): string {
	return `data:image/svg+xml;charset=utf8,${encodeURIComponent(uploadKeySvg(state))}`;
}

export function monoUploadSvg(size: number, color: string): string {
	const body = uploadGlyphSvg(size / 2, size / 2 + size * 0.05, size * 0.95, color, color);
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">${body}</svg>`;
}
