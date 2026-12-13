export type ClipSettings = {
	minutes?: number;
};

export type GlobalSettings = {
	port?: number | string;
	token?: string;
};

export const DEFAULT_MINUTES = 3;
export const MIN_MINUTES = 1;
export const MAX_MINUTES = 60;

export function normalizeMinutes(value: unknown): number {
	const parsed = typeof value === "string" && value.trim() !== "" ? Number(value) : value;
	if (typeof parsed !== "number" || !Number.isFinite(parsed)) {
		return DEFAULT_MINUTES;
	}
	return Math.min(MAX_MINUTES, Math.max(MIN_MINUTES, Math.round(parsed)));
}

export function minutesToSeconds(minutes: number): number {
	return normalizeMinutes(minutes) * 60;
}
