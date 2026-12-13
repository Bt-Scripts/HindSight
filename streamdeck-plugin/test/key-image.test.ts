import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { PALETTE } from "../src/glyph";
import { keyImageSvg, keyImageUri, keyLabel } from "../src/key-image";

describe("key images", () => {
	it("shows the clip length on the normal and disconnected states", () => {
		assert.equal(keyLabel("normal", 15), "15 MIN");
		assert.equal(keyLabel("disconnected", 1), "1 MIN");
		assert.ok(keyImageSvg("normal", 15).includes(">15 MIN<"));
		assert.ok(keyImageSvg("disconnected", 15).includes(">15 MIN<"));
	});

	it("labels the saving state", () => {
		assert.ok(keyImageSvg("saving", 15).includes(">SAVING<"));
	});

	it("draws a distinct image for each state", () => {
		const images = new Set([
			keyImageSvg("normal", 3),
			keyImageSvg("saving", 3),
			keyImageSvg("disconnected", 3),
		]);

		assert.equal(images.size, 3);
	});

	it("dims the glyph when disconnected", () => {
		const normal = keyImageSvg("normal", 3);
		const dim = keyImageSvg("disconnected", 3);

		assert.ok(normal.includes(PALETTE.ink));
		assert.ok(!dim.includes(PALETTE.ink));
		assert.ok(dim.includes(PALETTE.dim));
	});

	it("uses only flat colours", () => {
		for (const state of ["normal", "saving", "disconnected"] as const) {
			const svg = keyImageSvg(state, 3);

			assert.ok(!/gradient|filter|shadow|opacity/i.test(svg), state);
		}
	});

	it("encodes as an svg data uri that round-trips", () => {
		const uri = keyImageUri("normal", 5);
		const prefix = "data:image/svg+xml;charset=utf8,";

		assert.ok(uri.startsWith(prefix));
		assert.equal(decodeURIComponent(uri.slice(prefix.length)), keyImageSvg("normal", 5));
		assert.ok(!uri.includes("#"));
	});
});
