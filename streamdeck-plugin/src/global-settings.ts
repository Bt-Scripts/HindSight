import { parsePort, parseToken } from "./connection/endpoint";
import type { GlobalSettings } from "./settings";

export class GlobalSettingsStore {
	#current: GlobalSettings = {};

	get current(): GlobalSettings {
		return this.#current;
	}

	replace(next: GlobalSettings): boolean {
		const changed =
			parsePort(next.port) !== parsePort(this.#current.port) ||
			parseToken(next.token) !== parseToken(this.#current.token);
		this.#current = { ...next };
		return changed;
	}
}
