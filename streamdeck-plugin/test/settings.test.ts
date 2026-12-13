import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
	createEndpointResolver,
	connectionFilePath,
	endpointFromSettings,
	parseConnectionFile,
	parsePort,
	parseToken,
} from "../src/connection/endpoint";
import { GlobalSettingsStore } from "../src/global-settings";
import { DEFAULT_MINUTES, minutesToSeconds, normalizeMinutes } from "../src/settings";

describe("normalizeMinutes", () => {
	it("keeps whole minutes from 1 to 60", () => {
		assert.equal(normalizeMinutes(1), 1);
		assert.equal(normalizeMinutes(15), 15);
		assert.equal(normalizeMinutes(60), 60);
	});

	it("clamps out-of-range values", () => {
		assert.equal(normalizeMinutes(0), 1);
		assert.equal(normalizeMinutes(-5), 1);
		assert.equal(normalizeMinutes(61), 60);
		assert.equal(normalizeMinutes(5000), 60);
	});

	it("rounds fractions and parses numeric strings", () => {
		assert.equal(normalizeMinutes(2.6), 3);
		assert.equal(normalizeMinutes(" 7 "), 7);
	});

	it("falls back to the default for missing or invalid values", () => {
		for (const value of [undefined, null, "", "abc", Number.NaN, Infinity, {}, []]) {
			assert.equal(normalizeMinutes(value), DEFAULT_MINUTES);
		}
	});

	it("converts to seconds", () => {
		assert.equal(minutesToSeconds(15), 900);
		assert.equal(minutesToSeconds(undefined as unknown as number), 180);
	});
});

describe("parsePort and parseToken", () => {
	it("accepts integer ports in range, as numbers or strings", () => {
		assert.equal(parsePort(47811), 47811);
		assert.equal(parsePort(" 8080 "), 8080);
		assert.equal(parsePort("65535"), 65535);
	});

	it("rejects invalid ports", () => {
		for (const value of [0, 65536, -1, 1.5, "abc", "", undefined, null, "80a"]) {
			assert.equal(parsePort(value), undefined);
		}
	});

	it("trims tokens and rejects blank ones", () => {
		assert.equal(parseToken("  abc "), "abc");
		assert.equal(parseToken("   "), undefined);
		assert.equal(parseToken(12), undefined);
	});
});

describe("endpointFromSettings", () => {
	it("needs both port and token", () => {
		assert.deepEqual(endpointFromSettings({ port: 5000, token: "t" }), { port: 5000, token: "t" });
		assert.equal(endpointFromSettings({ port: 5000 }), undefined);
		assert.equal(endpointFromSettings({ token: "t" }), undefined);
		assert.equal(endpointFromSettings({}), undefined);
	});
});

describe("parseConnectionFile", () => {
	it("reads port and token from the app's file", () => {
		const raw = '{"port":47811,"token":"abc","protocol":1,"pid":123}';

		assert.deepEqual(parseConnectionFile(raw), { port: 47811, token: "abc" });
	});

	it("tolerates a byte order mark and a missing protocol field", () => {
		assert.deepEqual(parseConnectionFile('\uFEFF{"port":1234,"token":"x"}'), { port: 1234, token: "x" });
	});

	it("rejects malformed content", () => {
		const bad = [
			"",
			"not json",
			"[]",
			"null",
			'{"port":47811}',
			'{"token":"abc"}',
			'{"port":"x","token":"abc"}',
			'{"port":99999,"token":"abc"}',
			'{"port":47811,"token":""}',
			'{"port":47811,"token":"abc","protocol":2}',
		];
		for (const raw of bad) {
			assert.equal(parseConnectionFile(raw), undefined, raw);
		}
	});
});

describe("connectionFilePath", () => {
	it("points at Hindsight/connection.json under APPDATA", () => {
		const file = connectionFilePath("C:\\Users\\me\\AppData\\Roaming");

		assert.ok(file?.endsWith("connection.json"));
		assert.ok(file?.includes("Hindsight"));
		assert.equal(connectionFilePath(undefined), undefined);
	});
});

describe("createEndpointResolver", () => {
	const fileBody = '{"port":47811,"token":"from-file","protocol":1,"pid":1}';

	it("prefers global settings when port and token are both set", async () => {
		let reads = 0;
		const resolve = createEndpointResolver({
			getGlobals: () => ({ port: 5000, token: "from-settings" }),
			readFile: async () => {
				reads++;
				return fileBody;
			},
			appData: "C:\\appdata",
		});

		assert.deepEqual(await resolve(), {
			endpoint: { port: 5000, token: "from-settings" },
			source: "settings",
		});
		assert.equal(reads, 0);
	});

	it("falls back to the connection file when settings are incomplete", async () => {
		const resolve = createEndpointResolver({
			getGlobals: () => ({ port: 5000 }),
			readFile: async () => fileBody,
			appData: "C:\\appdata",
		});

		assert.deepEqual(await resolve(), {
			endpoint: { port: 47811, token: "from-file" },
			source: "connection-file",
		});
	});

	it("reads the file again on every call", async () => {
		const bodies = [fileBody, '{"port":47812,"token":"rotated"}'];
		let reads = 0;
		const resolve = createEndpointResolver({
			getGlobals: () => ({}),
			readFile: async () => bodies[Math.min(reads++, bodies.length - 1)] as string,
			appData: "C:\\appdata",
		});

		const first = await resolve();
		const second = await resolve();

		assert.equal(first?.endpoint.token, "from-file");
		assert.equal(second?.endpoint.token, "rotated");
		assert.equal(reads, 2);
	});

	it("resolves nothing when the file is missing, unreadable or APPDATA is unset", async () => {
		const missing = createEndpointResolver({
			getGlobals: () => ({}),
			readFile: async () => {
				throw new Error("ENOENT");
			},
			appData: "C:\\appdata",
		});
		const garbage = createEndpointResolver({
			getGlobals: () => ({}),
			readFile: async () => "{",
			appData: "C:\\appdata",
		});
		const noAppData = createEndpointResolver({
			getGlobals: () => ({}),
			readFile: async () => fileBody,
			appData: undefined,
		});

		assert.equal(await missing(), undefined);
		assert.equal(await garbage(), undefined);
		assert.equal(await noAppData(), undefined);
	});

	it("follows changes to the global settings between calls", async () => {
		let globals = {};
		const resolve = createEndpointResolver({
			getGlobals: () => globals,
			readFile: async () => fileBody,
			appData: "C:\\appdata",
		});

		assert.equal((await resolve())?.source, "connection-file");
		globals = { port: "6000", token: "manual" };

		assert.deepEqual(await resolve(), { endpoint: { port: 6000, token: "manual" }, source: "settings" });
	});
});

describe("GlobalSettingsStore", () => {
	it("reports a change only when the connection details differ", () => {
		const store = new GlobalSettingsStore();

		assert.equal(store.replace({}), false);
		assert.equal(store.replace({ port: 5000, token: "a" }), true);
		assert.equal(store.replace({ port: "5000", token: " a " }), false);
		assert.equal(store.replace({ port: 5001, token: "a" }), true);
		assert.equal(store.replace({}), true);
		assert.deepEqual(store.current, {});
	});
});
