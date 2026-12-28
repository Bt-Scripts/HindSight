import streamDeck from "@elgato/streamdeck";

import { SaveClip } from "./actions/save-clip";
import { UploadLatest } from "./actions/upload-latest";
import { createEndpointResolver } from "./connection/endpoint";
import { ConnectionManager } from "./connection/manager";
import { GlobalSettingsStore } from "./global-settings";
import type { GlobalSettings } from "./settings";

streamDeck.logger.setLevel("info");
streamDeck.settings.useLegacySettingsBehavior = true;

const globals = new GlobalSettingsStore();
const manager = new ConnectionManager({
	resolveEndpoint: createEndpointResolver({ getGlobals: () => globals.current }),
	logger: streamDeck.logger.createScope("connection"),
});

streamDeck.actions.registerAction(new SaveClip(manager));
streamDeck.actions.registerAction(new UploadLatest(manager));

await streamDeck.connect();

globals.replace(await streamDeck.settings.getGlobalSettings<GlobalSettings>());
manager.start();

streamDeck.settings.onDidReceiveGlobalSettings<GlobalSettings>((ev) => {
	if (globals.replace(ev.settings)) {
		streamDeck.logger.info("connection settings changed; reconnecting");
		manager.reconnectNow();
	}
});
