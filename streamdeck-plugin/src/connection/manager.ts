import { randomUUID } from "node:crypto";
import WebSocket from "ws";

import type { ResolvedEndpoint } from "./endpoint";
import {
	CLOSE_UNAUTHORIZED,
	helloRequest,
	parseServerMessage,
	saveClipRequest,
	uploadLatestRequest,
	type SaveResult,
	type ServerMessage,
	type UploadResult,
} from "./protocol";

export type ConnectionState = "disconnected" | "connecting" | "connected";

export type Failure = { ok: false; error: string; message?: string };

export type SaveOutcome = { ok: true; path?: string; seconds?: number; truncated?: boolean } | Failure;

export type UploadOutcome = { ok: true; url: string; path?: string; reused?: boolean } | Failure;

export type RequestHooks = {
	onStarted?: () => void;
};

export type SaveHooks = RequestHooks;

export type Logger = {
	info: (message: string) => void;
	warn: (message: string) => void;
	error: (message: string) => void;
};

export type ManagerOptions = {
	resolveEndpoint: () => Promise<ResolvedEndpoint | undefined>;
	logger: Logger;
	host?: string;
	baseDelayMs?: number;
	maxDelayMs?: number;
	unauthorizedDelayMs?: number;
	handshakeTimeoutMs?: number;
	saveTimeoutMs?: number;
	uploadTimeoutMs?: number;
	createId?: () => string;
};

type Reply = SaveResult | UploadResult;

type PendingRequest = {
	finish: (reply: Reply) => void;
	fail: (failure: Failure) => void;
	timer: NodeJS.Timeout;
	hooks: RequestHooks;
};

export const DEFAULT_BASE_DELAY_MS = 1000;
export const DEFAULT_MAX_DELAY_MS = 10000;
export const DEFAULT_HANDSHAKE_TIMEOUT_MS = 5000;
export const DEFAULT_SAVE_TIMEOUT_MS = 30000;
export const DEFAULT_UPLOAD_TIMEOUT_MS = 60 * 60 * 1000;
const LOOPBACK_HOST = "127.0.0.1";

export function backoffDelay(attempt: number, baseMs: number, maxMs: number): number {
	return Math.min(maxMs, baseMs * 2 ** Math.max(0, attempt));
}

export class ConnectionManager {
	readonly #options: Required<Omit<ManagerOptions, "resolveEndpoint" | "logger">> &
		Pick<ManagerOptions, "resolveEndpoint" | "logger">;
	readonly #pending = new Map<string, PendingRequest>();
	readonly #listeners = new Set<(state: ConnectionState) => void>();
	#state: ConnectionState = "disconnected";
	#socket: WebSocket | undefined;
	#token = "";
	#generation = 0;
	#attempt = 0;
	#retryTimer: NodeJS.Timeout | undefined;
	#handshakeTimer: NodeJS.Timeout | undefined;
	#unauthorized = false;
	#started = false;
	readonly #noted = new Set<string>();

	constructor(options: ManagerOptions) {
		this.#options = {
			host: LOOPBACK_HOST,
			baseDelayMs: DEFAULT_BASE_DELAY_MS,
			maxDelayMs: DEFAULT_MAX_DELAY_MS,
			unauthorizedDelayMs: DEFAULT_MAX_DELAY_MS,
			handshakeTimeoutMs: DEFAULT_HANDSHAKE_TIMEOUT_MS,
			saveTimeoutMs: DEFAULT_SAVE_TIMEOUT_MS,
			uploadTimeoutMs: DEFAULT_UPLOAD_TIMEOUT_MS,
			createId: randomUUID,
			...options,
		};
	}

	get state(): ConnectionState {
		return this.#state;
	}

	get isConnected(): boolean {
		return this.#state === "connected";
	}

	onStateChange(listener: (state: ConnectionState) => void): () => void {
		this.#listeners.add(listener);
		return () => {
			this.#listeners.delete(listener);
		};
	}

	start(): void {
		if (this.#started) {
			return;
		}
		this.#started = true;
		void this.#connect();
	}

	reconnectNow(): void {
		if (!this.#started) {
			return;
		}
		this.#teardown("reconnecting");
		this.#attempt = 0;
		this.#unauthorized = false;
		void this.#connect();
	}

	stop(): void {
		this.#started = false;
		this.#teardown("stopped");
	}

	save(seconds: number, hooks: RequestHooks = {}): Promise<SaveOutcome> {
		const build = (id: string, token: string) => saveClipRequest(id, seconds, token);
		return this.#request(build, this.#options.saveTimeoutMs, hooks, saveOutcome);
	}

	uploadLatest(hooks: RequestHooks = {}): Promise<UploadOutcome> {
		return this.#request(uploadLatestRequest, this.#options.uploadTimeoutMs, hooks, uploadOutcome);
	}

	#request<T>(
		build: (id: string, token: string) => string,
		timeoutMs: number,
		hooks: RequestHooks,
		toOutcome: (reply: Reply) => T,
	): Promise<T | Failure> {
		const socket = this.#socket;
		if (!this.isConnected || !socket) {
			return Promise.resolve({ ok: false, error: "not_connected" });
		}
		const id = this.#options.createId();
		return new Promise<T | Failure>((resolve) => {
			const timer = setTimeout(() => {
				this.#pending.delete(id);
				resolve({ ok: false, error: "timeout" });
			}, timeoutMs);
			this.#pending.set(id, { finish: (reply) => resolve(toOutcome(reply)), fail: resolve, timer, hooks });
			socket.send(build(id, this.#token), (err) => {
				if (err) {
					this.#fail(id, { ok: false, error: "send_failed", message: err.message });
				}
			});
		});
	}

	async #connect(): Promise<void> {
		const generation = ++this.#generation;
		this.#setState("connecting");
		let resolved: ResolvedEndpoint | undefined;
		try {
			resolved = await this.#options.resolveEndpoint();
		} catch (err) {
			this.#note(`endpoint lookup failed: ${describe(err)}`, "error");
		}
		if (generation !== this.#generation || !this.#started) {
			return;
		}
		if (!resolved) {
			this.#note("no Hindsight connection details found; waiting for the app", "info");
			this.#setState("disconnected");
			this.#scheduleRetry();
			return;
		}
		this.#open(generation, resolved);
	}

	#open(generation: number, resolved: ResolvedEndpoint): void {
		const { port, token } = resolved.endpoint;
		this.#token = token;
		this.#note(`connecting to port ${port} (${resolved.source})`, "info");
		const socket = new WebSocket(`ws://${this.#options.host}:${port}`, {
			handshakeTimeout: this.#options.handshakeTimeoutMs,
		});
		this.#socket = socket;
		this.#handshakeTimer = setTimeout(() => socket.terminate(), this.#options.handshakeTimeoutMs);

		socket.on("open", () => {
			if (generation === this.#generation) {
				socket.send(helloRequest(token));
			}
		});
		socket.on("message", (data) => {
			if (generation === this.#generation) {
				this.#onMessage(data.toString());
			}
		});
		socket.on("error", (err) => {
			if (generation === this.#generation) {
				this.#note(`socket error: ${describe(err)}`, "warn");
			}
		});
		socket.on("close", (code) => {
			if (generation === this.#generation) {
				this.#onClose(code);
			}
		});
	}

	#onMessage(raw: string): void {
		const message = parseServerMessage(raw);
		if (!message) {
			this.#options.logger.warn("ignored an unreadable message from Hindsight");
			return;
		}
		if (!this.isConnected) {
			this.#onHandshakeMessage(message);
			return;
		}
		this.#onSessionMessage(message);
	}

	#onHandshakeMessage(message: ServerMessage): void {
		if (message.type === "hello" && message.ok) {
			clearTimeout(this.#handshakeTimer);
			this.#attempt = 0;
			this.#unauthorized = false;
			this.#noted.clear();
			this.#setState("connected");
			this.#options.logger.info(
				`connected to ${message.app ?? "Hindsight"} ${message.version ?? ""}`.trim(),
			);
			return;
		}
		if (message.type === "error" && message.error === "unauthorized") {
			this.#unauthorized = true;
			return;
		}
		if (message.type === "hello") {
			this.#unauthorized = true;
		}
	}

	#onSessionMessage(message: ServerMessage): void {
		switch (message.type) {
			case "save_started":
			case "upload_started":
				this.#pending.get(message.id)?.hooks.onStarted?.();
				return;
			case "save_result":
			case "upload_result":
				this.#take(message.id)?.finish(message);
				return;
			case "error":
				if (message.id) {
					this.#fail(message.id, { ok: false, error: message.error, message: message.message });
				} else if (message.error === "unauthorized") {
					this.#unauthorized = true;
				} else {
					this.#options.logger.warn(`Hindsight reported an error: ${message.error}`);
				}
				return;
			default:
				return;
		}
	}

	#onClose(code: number): void {
		clearTimeout(this.#handshakeTimer);
		this.#socket = undefined;
		this.#failAll("disconnected");
		this.#setState("disconnected");
		if (code === CLOSE_UNAUTHORIZED || this.#unauthorized) {
			this.#unauthorized = true;
			this.#note("Hindsight rejected the token; check the pairing settings", "warn");
		} else {
			this.#note(`connection closed (code ${code})`, "info");
		}
		this.#scheduleRetry();
	}

	#scheduleRetry(): void {
		if (!this.#started) {
			return;
		}
		clearTimeout(this.#retryTimer);
		const { baseDelayMs, maxDelayMs, unauthorizedDelayMs } = this.#options;
		const delay = this.#unauthorized
			? unauthorizedDelayMs
			: backoffDelay(this.#attempt++, baseDelayMs, maxDelayMs);
		this.#retryTimer = setTimeout(() => void this.#connect(), delay);
	}

	#teardown(reason: string): void {
		this.#generation++;
		clearTimeout(this.#retryTimer);
		clearTimeout(this.#handshakeTimer);
		const socket = this.#socket;
		this.#socket = undefined;
		socket?.terminate();
		this.#failAll(reason);
		this.#setState("disconnected");
	}

	#take(id: string): PendingRequest | undefined {
		const pending = this.#pending.get(id);
		if (!pending) {
			return undefined;
		}
		clearTimeout(pending.timer);
		this.#pending.delete(id);
		return pending;
	}

	#fail(id: string, failure: Failure): void {
		this.#take(id)?.fail(failure);
	}

	#failAll(error: string): void {
		for (const id of [...this.#pending.keys()]) {
			this.#fail(id, { ok: false, error });
		}
	}

	#setState(state: ConnectionState): void {
		if (state === this.#state) {
			return;
		}
		this.#state = state;
		for (const listener of [...this.#listeners]) {
			listener(state);
		}
	}

	#note(message: string, level: "info" | "warn" | "error"): void {
		if (this.#noted.has(message)) {
			return;
		}
		this.#noted.add(message);
		this.#options.logger[level](message);
	}
}

function saveOutcome(reply: Reply): SaveOutcome {
	if (reply.type !== "save_result") {
		return { ok: false, error: "unexpected" };
	}
	return reply.ok
		? { ok: true, path: reply.path, seconds: reply.seconds, truncated: reply.truncated }
		: { ok: false, error: reply.error ?? "unknown", message: reply.message };
}

function uploadOutcome(reply: Reply): UploadOutcome {
	if (reply.type !== "upload_result") {
		return { ok: false, error: "unexpected" };
	}
	if (reply.ok && reply.url) {
		return { ok: true, url: reply.url, path: reply.path, reused: reply.reused };
	}
	return { ok: false, error: reply.error ?? "unknown", message: reply.message };
}

function describe(err: unknown): string {
	return err instanceof Error ? err.message : String(err);
}
