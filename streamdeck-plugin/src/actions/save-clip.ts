import streamDeck, {
	action,
	SingletonAction,
	type DidReceiveSettingsEvent,
	type KeyAction,
	type KeyDownEvent,
	type WillAppearEvent,
	type WillDisappearEvent,
} from "@elgato/streamdeck";

import type { ConnectionManager } from "../connection/manager";
import { keyImageUri, type KeyState } from "../key-image";
import { minutesToSeconds, normalizeMinutes, type ClipSettings } from "../settings";

export const SAVE_CLIP_UUID = "com.hindsight.replay.save-clip";
export const FEEDBACK_MS = 1000;

const logger = streamDeck.logger.createScope("save-clip");

@action({ UUID: SAVE_CLIP_UUID })
export class SaveClip extends SingletonAction<ClipSettings> {
	readonly #manager: ConnectionManager;
	readonly #saving = new Set<string>();
	readonly #visible = new Map<string, { target: KeyAction<ClipSettings>; minutes: number }>();

	constructor(manager: ConnectionManager) {
		super();
		this.#manager = manager;
		manager.onStateChange(() => void this.refreshAll());
	}

	async refreshAll(): Promise<void> {
		for (const [id, entry] of this.#visible) {
			if (!this.#saving.has(id)) {
				await this.#paint(entry.target, entry.minutes);
			}
		}
	}

	override async onWillAppear(ev: WillAppearEvent<ClipSettings>): Promise<void> {
		if (!ev.action.isKey()) {
			return;
		}
		const minutes = normalizeMinutes(ev.payload.settings.minutes);
		this.#visible.set(ev.action.id, { target: ev.action, minutes });
		await this.#paint(ev.action, minutes);
	}

	override onWillDisappear(ev: WillDisappearEvent<ClipSettings>): void {
		this.#visible.delete(ev.action.id);
		this.#saving.delete(ev.action.id);
	}

	override async onDidReceiveSettings(ev: DidReceiveSettingsEvent<ClipSettings>): Promise<void> {
		if (!ev.action.isKey()) {
			return;
		}
		const minutes = normalizeMinutes(ev.payload.settings.minutes);
		this.#visible.set(ev.action.id, { target: ev.action, minutes });
		if (!this.#saving.has(ev.action.id)) {
			await this.#paint(ev.action, minutes);
		}
	}

	override async onKeyDown(ev: KeyDownEvent<ClipSettings>): Promise<void> {
		const target = ev.action;
		const minutes = normalizeMinutes(ev.payload.settings.minutes);
		if (this.#saving.has(target.id)) {
			return;
		}
		if (!this.#manager.isConnected) {
			logger.info("save requested while not connected");
			await target.showAlert();
			return;
		}
		this.#saving.add(target.id);
		try {
			await this.#save(target, minutes);
		} finally {
			this.#saving.delete(target.id);
			await delay(FEEDBACK_MS);
			await this.#paint(target, this.#visible.get(target.id)?.minutes ?? minutes);
		}
	}

	async #save(target: KeyAction<ClipSettings>, minutes: number): Promise<void> {
		const outcome = await this.#manager.save(minutesToSeconds(minutes), {
			onStarted: () => void target.setImage(keyImageUri("saving", minutes)),
		});
		if (outcome.ok) {
			logger.info(`clip saved (${minutes} min)`);
			await target.showOk();
			return;
		}
		logger.warn(`clip not saved: ${outcome.error}`);
		await target.showAlert();
	}

	async #paint(target: KeyAction<ClipSettings>, minutes: number): Promise<void> {
		const state: KeyState = this.#manager.isConnected ? "normal" : "disconnected";
		await target.setImage(keyImageUri(state, minutes));
	}
}

function delay(ms: number): Promise<void> {
	return new Promise((resolve) => setTimeout(resolve, ms));
}
