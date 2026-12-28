import streamDeck, {
	action,
	SingletonAction,
	type KeyAction,
	type KeyDownEvent,
	type WillAppearEvent,
	type WillDisappearEvent,
} from "@elgato/streamdeck";

import type { ConnectionManager } from "../connection/manager";
import { uploadKeyUri, type UploadKeyState } from "../key-image";

export const UPLOAD_LATEST_UUID = "com.hindsight.replay.upload-latest";
export const FEEDBACK_MS = 1000;

type NoSettings = Record<string, never>;

const logger = streamDeck.logger.createScope("upload-latest");

@action({ UUID: UPLOAD_LATEST_UUID })
export class UploadLatest extends SingletonAction<NoSettings> {
	readonly #manager: ConnectionManager;
	readonly #uploading = new Set<string>();
	readonly #visible = new Map<string, KeyAction<NoSettings>>();

	constructor(manager: ConnectionManager) {
		super();
		this.#manager = manager;
		manager.onStateChange(() => void this.refreshAll());
	}

	async refreshAll(): Promise<void> {
		for (const [id, target] of this.#visible) {
			if (!this.#uploading.has(id)) {
				await this.#paint(target);
			}
		}
	}

	override async onWillAppear(ev: WillAppearEvent<NoSettings>): Promise<void> {
		if (!ev.action.isKey()) {
			return;
		}
		this.#visible.set(ev.action.id, ev.action);
		await this.#paint(ev.action, this.#uploading.has(ev.action.id) ? "uploading" : undefined);
	}

	override onWillDisappear(ev: WillDisappearEvent<NoSettings>): void {
		this.#visible.delete(ev.action.id);
	}

	override async onKeyDown(ev: KeyDownEvent<NoSettings>): Promise<void> {
		const target = ev.action;
		if (this.#uploading.has(target.id)) {
			return;
		}
		if (!this.#manager.isConnected) {
			logger.info("upload requested while not connected");
			await target.showAlert();
			return;
		}
		this.#uploading.add(target.id);
		try {
			await this.#upload(target);
		} finally {
			this.#uploading.delete(target.id);
			await delay(FEEDBACK_MS);
			await this.#paint(this.#visible.get(target.id) ?? target);
		}
	}

	async #upload(target: KeyAction<NoSettings>): Promise<void> {
		const outcome = await this.#manager.uploadLatest({
			onStarted: () => void target.setImage(uploadKeyUri("uploading")),
		});
		if (outcome.ok) {
			logger.info(outcome.reused ? "latest clip was already uploaded; link copied again" : "latest clip uploaded");
			await target.showOk();
			return;
		}
		logger.warn(`latest clip not uploaded: ${outcome.error}${outcome.message ? ` (${outcome.message})` : ""}`);
		await target.showAlert();
	}

	async #paint(target: KeyAction<NoSettings>, override?: UploadKeyState): Promise<void> {
		const state: UploadKeyState = override ?? (this.#manager.isConnected ? "normal" : "disconnected");
		await target.setImage(uploadKeyUri(state));
	}
}

function delay(ms: number): Promise<void> {
	return new Promise((resolve) => setTimeout(resolve, ms));
}
