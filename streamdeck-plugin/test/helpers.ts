import type { AddressInfo } from "node:net";
import type { IncomingMessage } from "node:http";
import { WebSocketServer, type WebSocket } from "ws";

import type { Endpoint } from "../src/connection/endpoint";
import { ConnectionManager, type Logger, type ManagerOptions } from "../src/connection/manager";

export const TOKEN = "secret-token";

export const silentLogger: Logger = {
	info: () => undefined,
	warn: () => undefined,
	error: () => undefined,
};

export type Received = Record<string, unknown>;

export type MockServer = {
	port: number;
	received: Received[];
	sockets: WebSocket[];
	requests: IncomingMessage[];
	close: () => Promise<void>;
};

export type ServerBehavior = (message: Received, socket: WebSocket) => void;

export async function startServer(
	behavior: ServerBehavior,
	port = 0,
): Promise<MockServer> {
	const received: Received[] = [];
	const sockets: WebSocket[] = [];
	const requests: IncomingMessage[] = [];
	const server = new WebSocketServer({ host: "127.0.0.1", port });
	server.on("connection", (socket, request) => {
		sockets.push(socket);
		requests.push(request);
		socket.on("message", (data) => {
			const message = JSON.parse(data.toString()) as Received;
			received.push(message);
			behavior(message, socket);
		});
	});
	await new Promise<void>((resolve) => server.once("listening", () => resolve()));
	return {
		port: (server.address() as AddressInfo).port,
		received,
		sockets,
		requests,
		close: () =>
			new Promise<void>((resolve) => {
				for (const client of server.clients) {
					client.terminate();
				}
				server.close(() => resolve());
			}),
	};
}

export const helloOk = {
	type: "hello",
	ok: true,
	app: "Hindsight",
	version: "0.1.0",
	protocol: 1,
	buffer_seconds: 900,
};

export function acceptingBehavior(extra?: ServerBehavior): ServerBehavior {
	return (message, socket) => {
		if (message.type === "hello") {
			if (message.token !== TOKEN) {
				socket.send(JSON.stringify({ type: "error", error: "unauthorized", message: "bad token" }));
				socket.close(4001, "unauthorized");
				return;
			}
			socket.send(JSON.stringify(helloOk));
			return;
		}
		extra?.(message, socket);
	};
}

export function makeManager(
	endpoint: () => Endpoint | undefined,
	overrides: Partial<ManagerOptions> = {},
): ConnectionManager {
	return new ConnectionManager({
		resolveEndpoint: async () => {
			const value = endpoint();
			return value ? { endpoint: value, source: "settings" } : undefined;
		},
		logger: silentLogger,
		baseDelayMs: 10,
		maxDelayMs: 40,
		unauthorizedDelayMs: 40,
		handshakeTimeoutMs: 500,
		saveTimeoutMs: 1000,
		...overrides,
	});
}

export async function waitFor(
	predicate: () => boolean,
	description: string,
	timeoutMs = 2000,
): Promise<void> {
	const deadline = Date.now() + timeoutMs;
	while (!predicate()) {
		if (Date.now() > deadline) {
			throw new Error(`timed out waiting for ${description}`);
		}
		await new Promise((resolve) => setTimeout(resolve, 5));
	}
}

export function reply(socket: WebSocket, message: Received): void {
	socket.send(JSON.stringify(message));
}
