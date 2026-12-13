import { readFile } from "node:fs/promises";
import path from "node:path";

import type { GlobalSettings } from "../settings";

export type Endpoint = {
	port: number;
	token: string;
};

export type EndpointSource = "settings" | "connection-file";

export type ResolvedEndpoint = {
	endpoint: Endpoint;
	source: EndpointSource;
};

export type FileReader = (file: string) => Promise<string>;

export type EndpointResolverOptions = {
	getGlobals: () => GlobalSettings;
	readFile?: FileReader;
	appData?: string | undefined;
};

const MIN_PORT = 1;
const MAX_PORT = 65535;
const SUPPORTED_PROTOCOL = 1;

export function parsePort(value: unknown): number | undefined {
	const parsed = typeof value === "string" && value.trim() !== "" ? Number(value) : value;
	if (typeof parsed !== "number" || !Number.isInteger(parsed)) {
		return undefined;
	}
	return parsed >= MIN_PORT && parsed <= MAX_PORT ? parsed : undefined;
}

export function parseToken(value: unknown): string | undefined {
	if (typeof value !== "string") {
		return undefined;
	}
	const trimmed = value.trim();
	return trimmed.length > 0 ? trimmed : undefined;
}

export function endpointFromSettings(globals: GlobalSettings): Endpoint | undefined {
	const port = parsePort(globals.port);
	const token = parseToken(globals.token);
	return port !== undefined && token !== undefined ? { port, token } : undefined;
}

export function parseConnectionFile(raw: string): Endpoint | undefined {
	let value: unknown;
	try {
		value = JSON.parse(raw.replace(/^﻿/, ""));
	} catch {
		return undefined;
	}
	if (typeof value !== "object" || value === null) {
		return undefined;
	}
	const record = value as Record<string, unknown>;
	if (record.protocol !== undefined && record.protocol !== SUPPORTED_PROTOCOL) {
		return undefined;
	}
	const port = parsePort(record.port);
	const token = parseToken(record.token);
	return port !== undefined && token !== undefined ? { port, token } : undefined;
}

export function connectionFilePath(appData: string | undefined): string | undefined {
	return appData ? path.join(appData, "Hindsight", "connection.json") : undefined;
}

export function createEndpointResolver(options: EndpointResolverOptions) {
	const read = options.readFile ?? ((file: string) => readFile(file, "utf8"));
	const appData = "appData" in options ? options.appData : process.env.APPDATA;

	return async function resolveEndpoint(): Promise<ResolvedEndpoint | undefined> {
		const fromSettings = endpointFromSettings(options.getGlobals());
		if (fromSettings) {
			return { endpoint: fromSettings, source: "settings" };
		}
		const file = connectionFilePath(appData);
		if (!file) {
			return undefined;
		}
		try {
			const fromFile = parseConnectionFile(await read(file));
			return fromFile ? { endpoint: fromFile, source: "connection-file" } : undefined;
		} catch {
			return undefined;
		}
	};
}
