export const PROTOCOL_VERSION = 1;
export const CLIENT_NAME = "streamdeck";
export const CLIENT_VERSION = "0.1.0";
export const CLOSE_UNAUTHORIZED = 4001;

export type ErrorCode =
	| "unauthorized"
	| "bad_request"
	| "busy"
	| "not_recording"
	| "disk_full"
	| "internal"
	| "not_configured"
	| "no_clips"
	| "upload_failed";

export type HelloReply = {
	type: "hello";
	ok: boolean;
	app?: string;
	version?: string;
	protocol?: number;
	buffer_seconds?: number;
};

export type SaveStarted = { type: "save_started"; id: string };

export type SaveResult = {
	type: "save_result";
	id: string;
	ok: boolean;
	path?: string;
	seconds?: number;
	truncated?: boolean;
	error?: string;
	message?: string;
};

export type UploadStarted = { type: "upload_started"; id: string };

export type UploadResult = {
	type: "upload_result";
	id: string;
	ok: boolean;
	url?: string;
	path?: string;
	reused?: boolean;
	error?: string;
	message?: string;
};

export type ServerError = {
	type: "error";
	id?: string;
	error: string;
	message?: string;
};

export type ServerMessage =
	| HelloReply
	| SaveStarted
	| SaveResult
	| UploadStarted
	| UploadResult
	| ServerError
	| { type: "pong" }
	| { type: "status"; ok: boolean; recording?: boolean; paused?: boolean; buffer_seconds?: number };

export function helloRequest(token: string): string {
	return JSON.stringify({ type: "hello", token, client: CLIENT_NAME, version: CLIENT_VERSION });
}

export function saveClipRequest(id: string, seconds: number, token: string): string {
	return JSON.stringify({ type: "save_clip", id, seconds, token });
}

export function uploadLatestRequest(id: string, token: string): string {
	return JSON.stringify({ type: "upload_latest", id, token });
}

function isRecord(value: unknown): value is Record<string, unknown> {
	return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function parseServerMessage(raw: string): ServerMessage | undefined {
	let value: unknown;
	try {
		value = JSON.parse(raw);
	} catch {
		return undefined;
	}
	if (!isRecord(value) || typeof value.type !== "string") {
		return undefined;
	}
	return value as ServerMessage;
}
