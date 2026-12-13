const DEFAULT_MINUTES = 3;
const MIN_MINUTES = 1;
const MAX_MINUTES = 60;
const MIN_PORT = 1;
const MAX_PORT = 65535;
const SAVE_DELAY_MS = 400;

const presets = document.getElementById("presets");
const minutesInput = document.getElementById("minutes");
const portInput = document.getElementById("port");
const tokenInput = document.getElementById("token");
const revealButton = document.getElementById("reveal");

let socket = null;
let context = "";
let settings = { minutes: DEFAULT_MINUTES };
let globals = {};
let globalsTimer = null;

function parseMinutes(value) {
	const text = String(value).trim();
	if (!/^[0-9]+$/.test(text)) {
		return null;
	}
	const minutes = Number(text);
	return minutes >= MIN_MINUTES && minutes <= MAX_MINUTES ? minutes : null;
}

function parsePort(value) {
	const text = String(value).trim();
	if (!/^[0-9]+$/.test(text)) {
		return null;
	}
	const port = Number(text);
	return port >= MIN_PORT && port <= MAX_PORT ? port : null;
}

function send(message) {
	if (socket && socket.readyState === WebSocket.OPEN) {
		socket.send(JSON.stringify(message));
	}
}

function currentMinutes() {
	return parseMinutes(settings.minutes) ?? DEFAULT_MINUTES;
}

function renderMinutes() {
	const minutes = currentMinutes();
	for (const button of presets.querySelectorAll("button")) {
		button.setAttribute("aria-checked", String(Number(button.dataset.minutes) === minutes));
	}
	if (document.activeElement !== minutesInput) {
		minutesInput.value = String(minutes);
		minutesInput.removeAttribute("aria-invalid");
	}
}

function renderConnection() {
	if (document.activeElement !== portInput) {
		portInput.value = globals.port === undefined ? "" : String(globals.port);
	}
	if (document.activeElement !== tokenInput) {
		tokenInput.value = typeof globals.token === "string" ? globals.token : "";
	}
}

function saveMinutes(minutes) {
	settings = { ...settings, minutes };
	send({ event: "setSettings", context, payload: settings });
	renderMinutes();
}

function saveGlobals() {
	clearTimeout(globalsTimer);
	globalsTimer = setTimeout(() => {
		const next = { ...globals };
		const portText = portInput.value.trim();
		const token = tokenInput.value.trim();
		const port = parsePort(portText);
		const portValid = portText === "" || port !== null;
		portInput.setAttribute("aria-invalid", String(!portValid));
		if (!portValid) {
			return;
		}
		if (port === null) {
			delete next.port;
		} else {
			next.port = port;
		}
		if (token === "") {
			delete next.token;
		} else {
			next.token = token;
		}
		globals = next;
		send({ event: "setGlobalSettings", context, payload: globals });
	}, SAVE_DELAY_MS);
}

presets.addEventListener("click", (event) => {
	const button = event.target.closest("button");
	if (button) {
		saveMinutes(Number(button.dataset.minutes));
	}
});

minutesInput.addEventListener("input", () => {
	const minutes = parseMinutes(minutesInput.value);
	minutesInput.setAttribute("aria-invalid", String(minutes === null));
	if (minutes !== null) {
		saveMinutes(minutes);
	}
});

minutesInput.addEventListener("blur", () => {
	renderMinutes();
});

portInput.addEventListener("input", saveGlobals);
tokenInput.addEventListener("input", saveGlobals);

portInput.addEventListener("blur", () => {
	portInput.removeAttribute("aria-invalid");
	renderConnection();
});

revealButton.addEventListener("click", () => {
	const reveal = tokenInput.type === "password";
	tokenInput.type = reveal ? "text" : "password";
	revealButton.textContent = reveal ? "Hide" : "Show";
	revealButton.setAttribute("aria-pressed", String(reveal));
});

function onMessage(event) {
	const message = JSON.parse(event.data);
	if (message.event === "didReceiveSettings") {
		settings = message.payload.settings || {};
		renderMinutes();
	} else if (message.event === "didReceiveGlobalSettings") {
		globals = message.payload.settings || {};
		renderConnection();
	}
}

function connectElgatoStreamDeckSocket(port, uuid, registerEvent, info, actionInfo) {
	context = uuid;
	const action = JSON.parse(actionInfo);
	settings = (action.payload && action.payload.settings) || {};
	renderMinutes();
	socket = new WebSocket("ws://127.0.0.1:" + port);
	socket.addEventListener("open", () => {
		send({ event: registerEvent, uuid });
		send({ event: "getGlobalSettings", context: uuid });
	});
	socket.addEventListener("message", onMessage);
}

window.connectElgatoStreamDeckSocket = connectElgatoStreamDeckSocket;
