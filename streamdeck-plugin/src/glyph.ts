export const PALETTE = {
	plate: "#17191E",
	surface: "#22252B",
	border: "#2E3238",
	text: "#ECEDEE",
	muted: "#8A8F98",
	accent: "#E5484D",
	ink: "#F2F3F5",
	dim: "#5A5F68",
} as const;

export const GLYPH = {
	boxRatio: 0.64,
	ringRadius: 0.36,
	ringStroke: 0.15,
	gapStartDeg: 95,
	gapEndDeg: 160,
	arrowApexDeg: 125,
	arrowHalfBase: 0.13,
	dotRadius: 0.14,
	plateCorner: 0.22,
} as const;

export type Point = { x: number; y: number };

export type GlyphColors = {
	ring: string;
	dot: string;
};

export function polar(cx: number, cy: number, scale: number, radius: number, deg: number): Point {
	const rad = (deg * Math.PI) / 180;
	return { x: cx + scale * radius * Math.cos(rad), y: cy - scale * radius * Math.sin(rad) };
}

function fmt(value: number): string {
	return String(Math.round(value * 1000) / 1000);
}

function pt(p: Point): string {
	return `${fmt(p.x)} ${fmt(p.y)}`;
}

export function arrowPoints(cx: number, cy: number, scale: number): [Point, Point, Point] {
	const { ringRadius, arrowHalfBase, gapStartDeg, arrowApexDeg } = GLYPH;
	return [
		polar(cx, cy, scale, ringRadius - arrowHalfBase, gapStartDeg),
		polar(cx, cy, scale, ringRadius + arrowHalfBase, gapStartDeg),
		polar(cx, cy, scale, ringRadius, arrowApexDeg),
	];
}

export function glyphSvg(cx: number, cy: number, scale: number, colors: GlyphColors): string {
	const { ringRadius, ringStroke, gapStartDeg, gapEndDeg, dotRadius } = GLYPH;
	const start = polar(cx, cy, scale, ringRadius, gapEndDeg);
	const end = polar(cx, cy, scale, ringRadius, gapStartDeg);
	const r = fmt(scale * ringRadius);
	const ring = `<path d="M${pt(start)}A${r} ${r} 0 1 0 ${pt(end)}" fill="none" stroke="${colors.ring}" stroke-width="${fmt(scale * ringStroke)}"/>`;
	const arrow = `<polygon points="${arrowPoints(cx, cy, scale).map(pt).join(" ")}" fill="${colors.ring}"/>`;
	const dot = `<circle cx="${fmt(cx)}" cy="${fmt(cy)}" r="${fmt(scale * dotRadius)}" fill="${colors.dot}"/>`;
	return ring + arrow + dot;
}

export function monoGlyphSvg(size: number, color: string): string {
	const body = glyphSvg(size / 2, size / 2, size * 0.9, { ring: color, dot: color });
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">${body}</svg>`;
}

export function plateGlyphSvg(size: number, cornerRatio: number): string {
	const body = glyphSvg(size / 2, size / 2, size * GLYPH.boxRatio, {
		ring: PALETTE.ink,
		dot: PALETTE.accent,
	});
	const rx = fmt(size * cornerRatio);
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}"><rect width="${size}" height="${size}" rx="${rx}" fill="${PALETTE.plate}"/>${body}</svg>`;
}
