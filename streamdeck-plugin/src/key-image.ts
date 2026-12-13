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
