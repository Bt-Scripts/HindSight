import assert from "node:assert/strict";
import { afterEach, describe, it } from "node:test";

import { backoffDelay, type ConnectionManager, type ConnectionState } from "../src/connection/manager";
import {
	acceptingBehavior,
	makeManager,
	reply,
	startServer,
	TOKEN,
	waitFor,
	type MockServer,
} from "./helpers";

const servers: MockServer[] = [];
const managers: ConnectionManager[] = [];

afterEach(async () => {
	for (const manager of managers.splice(0)) {
		manager.stop();
	}
	for (const server of servers.splice(0)) {
		await server.close();
	}
});

async function serve(extra?: Parameters<typeof acceptingBehavior>[0]): Promise<MockServer> {
	const server = await startServer(acceptingBehavior(extra));
	servers.push(server);
	return server;
}

function track(manager: ConnectionManager): ConnectionManager {
	managers.push(manager);
	return manager;
}

async function connected(server: MockServer): Promise<ConnectionManager> {
	const manager = track(makeManager(() => ({ port: server.port, token: TOKEN })));
	manager.start();
	await waitFor(() => manager.isConnected, "connected state");
	return manager;
}

describe("backoffDelay", () => {
	it("doubles from one second and caps at ten seconds", () => {
		const delays = [0, 1, 2, 3, 4, 5, 9].map((attempt) => backoffDelay(attempt, 1000, 10000));

		assert.deepEqual(delays, [1000, 2000, 4000, 8000, 10000, 10000, 10000]);
	});
});

describe("hello handshake", () => {
	it("sends hello with the token and client info and no Origin header", async () => {
		const server = await serve();

		await connected(server);

		assert.deepEqual(server.received[0], {
			type: "hello",
			token: TOKEN,
			client: "streamdeck",
			version: "0.1.0",
		});
		assert.equal(server.requests[0]?.headers.origin, undefined);
	});

	it("reports state changes in order", async () => {
		const server = await serve();
		const manager = track(makeManager(() => ({ port: server.port, token: TOKEN })));
		const states: ConnectionState[] = [];
		manager.onStateChange((state) => states.push(state));

		manager.start();
		await waitFor(() => manager.isConnected, "connected state");

		assert.deepEqual(states, ["connecting", "connected"]);
	});
});

describe("save flow", () => {
	it("sends save_clip with a unique id and resolves on save_result ok", async () => {
		const server = await serve((message, socket) => {
			if (message.type === "save_clip") {
				reply(socket, { type: "save_started", id: message.id as string });
				reply(socket, {
					type: "save_result",
					id: message.id as string,
					ok: true,
					path: "C:\\clips\\a.mp4",
					seconds: message.seconds as number,
					truncated: false,
				});
			}
		});
		const manager = await connected(server);
		let started = 0;

		const first = await manager.save(180, { onStarted: () => started++ });
		const second = await manager.save(900);

		assert.deepEqual(first, { ok: true, path: "C:\\clips\\a.mp4", seconds: 180, truncated: false });
		assert.equal(second.ok, true);
		assert.equal(started, 1);
		const saves = server.received.filter((m) => m.type === "save_clip");
		assert.equal(saves.length, 2);
		assert.equal(saves[0]?.seconds, 180);
		assert.equal(saves[0]?.token, TOKEN);
		assert.notEqual(saves[0]?.id, saves[1]?.id);
	});

	it("reports the error code when save_result is not ok", async () => {
		const server = await serve((message, socket) => {
			if (message.type === "save_clip") {
				reply(socket, {
					type: "save_result",
					id: message.id as string,
					ok: false,
					error: "disk_full",
					message: "no space",
				});
			}
		});
		const manager = await connected(server);

		const outcome = await manager.save(60);

		assert.deepEqual(outcome, { ok: false, error: "disk_full", message: "no space" });
	});

	it("fails the matching save when the server answers with an error", async () => {
		const server = await serve((message, socket) => {
			if (message.type === "save_clip") {
				reply(socket, { type: "error", id: message.id as string, error: "busy", message: "saving" });
			}
		});
		const manager = await connected(server);

		const outcome = await manager.save(60);

		assert.deepEqual(outcome, { ok: false, error: "busy", message: "saving" });
	});

	it("keeps concurrent saves apart by id", async () => {
		const ids: string[] = [];
		const server = await serve((message, socket) => {
			if (message.type === "save_clip") {
				ids.push(message.id as string);
				if (ids.length === 2) {
					for (const id of [...ids].reverse()) {
						reply(socket, { type: "save_result", id, ok: id === ids[0], error: "busy" });
					}
				}
			}
		});
		const manager = await connected(server);

		const [first, second] = await Promise.all([manager.save(60), manager.save(120)]);

		assert.equal(first.ok, true);
		assert.deepEqual(second, { ok: false, error: "busy", message: undefined });
	});

	it("times out when the server never sends a result", async () => {
		const server = await serve();
		const manager = track(
			makeManager(() => ({ port: server.port, token: TOKEN }), { saveTimeoutMs: 60 }),
		);
		manager.start();
		await waitFor(() => manager.isConnected, "connected state");

		const outcome = await manager.save(60);

		assert.deepEqual(outcome, { ok: false, error: "timeout" });
	});

	it("fails immediately when not connected", async () => {
		const manager = track(makeManager(() => undefined));

		const outcome = await manager.save(60);

		assert.deepEqual(outcome, { ok: false, error: "not_connected" });
	});

	it("fails an in-flight save when the connection drops", async () => {
		const server = await serve();
		const manager = await connected(server);

		const pending = manager.save(60);
		await waitFor(() => server.received.some((m) => m.type === "save_clip"), "save request");
		server.sockets[0]?.terminate();

		assert.deepEqual(await pending, { ok: false, error: "disconnected" });
	});
});

describe("upload flow", () => {
	it("sends upload_latest with a unique id and resolves with the link", async () => {
		const server = await serve((message, socket) => {
			if (message.type === "upload_latest") {
				reply(socket, { type: "upload_started", id: message.id as string });
				reply(socket, {
					type: "upload_result",
					id: message.id as string,
					ok: true,
					url: "https://cdn.example.test/u/a.mp4",
					path: "C:\\clips\\a.mp4",
					reused: false,
				});
			}
		});
		const manager = await connected(server);
		let started = 0;

		const outcome = await manager.uploadLatest({ onStarted: () => started++ });

		assert.deepEqual(outcome, { ok: true, url: "https://cdn.example.test/u/a.mp4", path: "C:\\clips\\a.mp4", reused: false });
		assert.equal(started, 1);
		const uploads = server.received.filter((m) => m.type === "upload_latest");
		assert.equal(uploads.length, 1);
		assert.equal(uploads[0]?.token, TOKEN);
		assert.equal(typeof uploads[0]?.id, "string");
	});

	it("reports the error code when the upload fails", async () => {
		const server = await serve((message, socket) => {
			if (message.type === "upload_latest") {
				reply(socket, { type: "upload_result", id: message.id as string, ok: false, error: "not_configured", message: "set share.server" });
			}
		});
		const manager = await connected(server);

		const outcome = await manager.uploadLatest();

		assert.deepEqual(outcome, { ok: false, error: "not_configured", message: "set share.server" });
	});

	it("does not mix up a save and an upload running together", async () => {
		const server = await serve((message, socket) => {
			if (message.type === "upload_latest") {
				setTimeout(() => reply(socket, { type: "upload_result", id: message.id as string, ok: true, url: "https://x/u/b.mp4" }), 20);
			}
			if (message.type === "save_clip") {
				reply(socket, { type: "save_result", id: message.id as string, ok: true, path: "C:\\a.mp4", seconds: 60, truncated: false });
			}
		});
		const manager = await connected(server);

		const [upload, save] = await Promise.all([manager.uploadLatest(), manager.save(60)]);

		assert.equal(upload.ok && upload.url, "https://x/u/b.mp4");
		assert.equal(save.ok && save.path, "C:\\a.mp4");
	});

	it("waits longer than a save but still times out", async () => {
		const server = await serve();
		const manager = track(
			makeManager(() => ({ port: server.port, token: TOKEN }), { saveTimeoutMs: 20, uploadTimeoutMs: 80 }),
		);
		manager.start();
		await waitFor(() => manager.isConnected, "connected state");

		const began = Date.now();
		const outcome = await manager.uploadLatest();

		assert.deepEqual(outcome, { ok: false, error: "timeout" });
		assert.ok(Date.now() - began >= 70);
	});

	it("fails immediately when not connected, and when the connection drops", async () => {
		const offline = track(makeManager(() => undefined));
		assert.deepEqual(await offline.uploadLatest(), { ok: false, error: "not_connected" });

		const server = await serve();
		const manager = await connected(server);
		const pending = manager.uploadLatest();
		await waitFor(() => server.received.some((m) => m.type === "upload_latest"), "upload request");
		server.sockets[0]?.terminate();

		assert.deepEqual(await pending, { ok: false, error: "disconnected" });
	});
});

describe("reconnect", () => {
	it("reconnects and says hello again after the server drops the socket", async () => {
		const server = await serve();
		const manager = await connected(server);

		server.sockets[0]?.terminate();
		await waitFor(() => !manager.isConnected, "disconnected state");
		await waitFor(() => manager.isConnected, "reconnected state");

		assert.equal(server.received.filter((m) => m.type === "hello").length, 2);
	});

	it("keeps retrying, re-resolving the endpoint each attempt, until the app appears", async () => {
		const probe = await startServer(acceptingBehavior());
		const port = probe.port;
		await probe.close();
		let lookups = 0;
		const manager = track(
			makeManager(() => {
				lookups++;
				return { port, token: TOKEN };
			}),
		);

		manager.start();
		await waitFor(() => lookups >= 3, "three endpoint lookups");
		assert.equal(manager.isConnected, false);
		const late = await startServer(acceptingBehavior(), port);
		servers.push(late);
		await waitFor(() => manager.isConnected, "connected after the app starts");

		assert.ok(lookups >= 3);
	});

	it("waits and retries while no connection details exist", async () => {
		let lookups = 0;
		const manager = track(
			makeManager(() => {
				lookups++;
				return undefined;
			}),
		);

		manager.start();
		await waitFor(() => lookups >= 3, "repeated lookups");

		assert.equal(manager.state, "disconnected");
	});

	it("switches endpoint immediately on reconnectNow", async () => {
		const first = await serve();
		const second = await serve();
		let port = first.port;
		const manager = track(makeManager(() => ({ port, token: TOKEN })));
		manager.start();
		await waitFor(() => manager.isConnected, "first connection");

		port = second.port;
		manager.reconnectNow();
		await waitFor(() => second.received.length > 0 && manager.isConnected, "second connection");

		assert.equal(second.received[0]?.type, "hello");
	});
});

describe("unauthorized", () => {
	it("stays disconnected, keeps retrying slowly and refuses saves", async () => {
		const server = await serve();
		const manager = track(makeManager(() => ({ port: server.port, token: "wrong" })));

		manager.start();
		await waitFor(() => server.received.length >= 2, "a second hello attempt");

		assert.equal(manager.isConnected, false);
		assert.deepEqual(await manager.save(60), { ok: false, error: "not_connected" });
	});

	it("recovers once the token is corrected", async () => {
		const server = await serve();
		let token = "wrong";
		const manager = track(makeManager(() => ({ port: server.port, token })));
		manager.start();
		await waitFor(() => server.received.length >= 1, "first hello attempt");

		token = TOKEN;
		await waitFor(() => manager.isConnected, "connected with the right token");

		assert.equal(manager.isConnected, true);
	});
});
