import { readFile } from "node:fs/promises";
import path from "node:path";
import { expect, type TestInfo } from "@playwright/test";
import { QUALITIES, SCREEN_HEIGHTS } from "../src/player/decisions";
import { test } from "./test";

/**
 * The server finds a quality made ahead of time only for a request `truckbed-server prepare` made
 * it for: those listed in crates/server/src/prepare-shapes.json. These hold the web player and
 * that list together, and a field the API gains fails here until someone says which kind it is.
 * No page and no server, so it runs once, in the `logic` project.
 */

type Quality = { id: string; maxHeight: number | null; maxBitrate: number | null };
type Shapes = { qualities: Quality[]; preferredMaxHeight: number[]; capabilities: { name: string; capabilities: object }[] };
type Schema = { properties: object };
type OpenApi = { components: { schemas: { PlaybackRequest: Schema; ClientCapabilities: Schema } } };

/** Fields of a playback request the list holds no values for, and why. */
const NOT_LISTED = {
  fileId: "prepare goes through every video file",
  audioStreamIndex: "prepare goes through a file's own audio tracks",
  burnSubtitle: "prepare goes through a file's embedded image subtitles",
  startMs: "where playing starts doesn't change a rendition",
  streamToken: "how the player signs its requests doesn't change a rendition",
  replacesSession: "the playback taken over doesn't change a rendition",
};

const fromRoot = async <T>(info: TestInfo, file: string) => JSON.parse(await readFile(path.join(info.project.testDir, "../../..", file), "utf8")) as T;
const shapesList = (info: TestInfo) => fromRoot<Shapes>(info, "crates/server/src/prepare-shapes.json");

/** What `a` has and `b` doesn't. */
const without = <T>(a: readonly T[], b: readonly T[]) => a.filter((x) => !b.includes(x));

test("the quality menu and the list of request shapes offer the same qualities", async ({}, info) => {
  const spell = (q: Quality) => `${q.id}: maxHeight ${q.maxHeight}, maxBitrate ${q.maxBitrate}`;
  const player = QUALITIES.map(spell);
  const listed = (await shapesList(info)).qualities.map(spell);
  expect(without(player, listed), "in QUALITIES (decisions.ts), missing from prepare-shapes.json").toEqual([]);
  expect(without(listed, player), "in prepare-shapes.json, missing from QUALITIES (decisions.ts)").toEqual([]);
});

test("the screen heights the player can ask for are the listed ones", async ({}, info) => {
  const listed = (await shapesList(info)).preferredMaxHeight;
  expect(without(SCREEN_HEIGHTS, listed), "in SCREEN_HEIGHTS, missing from preferredMaxHeight in prepare-shapes.json").toEqual([]);
  expect(without(listed, SCREEN_HEIGHTS), "in preferredMaxHeight in prepare-shapes.json, missing from SCREEN_HEIGHTS").toEqual([]);
});

test("every field of a playback request is listed, or known not to need it", async ({}, info) => {
  const shapes = await shapesList(info);
  const { schemas } = (await fromRoot<OpenApi>(info, "openapi.json")).components;
  const unsorted = without(Object.keys(schemas.PlaybackRequest.properties), [...Object.keys(shapes), ...Object.keys(NOT_LISTED)]);
  expect(unsorted, "fields of PlaybackRequest (openapi.json) neither in prepare-shapes.json nor in NOT_LISTED").toEqual([]);

  const fields = Object.keys(schemas.ClientCapabilities.properties);
  expect(shapes.capabilities.length, "capability sets in prepare-shapes.json").toBeGreaterThan(0);
  for (const { name, capabilities } of shapes.capabilities) {
    expect(without(fields, Object.keys(capabilities)), `fields of ClientCapabilities (openapi.json) missing from "${name}" in prepare-shapes.json`).toEqual([]);
    expect(without(Object.keys(capabilities), fields), `keys of "${name}" in prepare-shapes.json that ClientCapabilities (openapi.json) doesn't have`).toEqual([]);
  }
});
