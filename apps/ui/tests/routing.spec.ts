import { readdir } from "node:fs/promises";
import path from "node:path";
import { expect } from "@playwright/test";
import config, { ALONE, FIRST_RUN, LOGIC, ROUTED } from "../playwright.config";
import { test } from "./test";

/**
 * Where each spec runs (playwright.config.ts): a name that no file has would send a renamed spec
 * back to the desktop tier alone unnoticed, and a spec no project takes would never run. A spec costs
 * a run of each of its tests at every tier it is given, so each entry says why, and a new spec starts
 * at one tier. No page, so it runs once, in the `logic` project.
 */

const specFiles = async (testDir: string) => (await readdir(testDir, { recursive: true })).filter((file) => file.endsWith(".spec.ts")).map((file) => path.basename(file));

/** Whether a file has one of these names; `*` stands for the start of one, as in `*.alone.spec.ts`. */
function named(file: string, patterns: unknown): boolean {
  return [patterns ?? []].flat().some((pattern) => {
    if (typeof pattern !== "string" || pattern.lastIndexOf("*") > 0) throw new Error(`a pattern this test can't read: ${String(pattern)}`);
    return pattern.startsWith("*") ? file.endsWith(pattern.slice(1)) : file === pattern;
  });
}

/** The projects that run a file. */
const projectsOf = (file: string) =>
  (config.projects ?? []).filter((project) => named(file, project.testMatch ?? config.testMatch) && !named(file, project.testIgnore)).map((project) => project.name);

test("every spec named in the routing exists, and is named once", async ({}, info) => {
  const files = await specFiles(info.project.testDir);
  const routed = [...ROUTED.map(({ spec }) => spec), ...LOGIC];
  expect(routed.filter((name) => !files.includes(name)), "routed, but no such file").toEqual([]);
  expect(routed.filter((name, i) => routed.indexOf(name) !== i), "routed twice").toEqual([]);
  expect(ROUTED.filter(({ why }) => why.trim() === "").map(({ spec }) => spec), "routed without a reason").toEqual([]);
  expect(ROUTED.filter(({ tiers }) => tiers.join() === "lg").map(({ spec }) => spec), "routed to lg alone, where a spec no list names runs: take it out").toEqual([]);
});

test("every spec runs in the projects it is routed to, and in at least one", async ({}, info) => {
  const files = await specFiles(info.project.testDir);
  expect(files.length, "spec files found").toBeGreaterThan(50);
  expect(files.filter((file) => projectsOf(file).length === 0), "in no project").toEqual([]);
  for (const { spec, tiers } of ROUTED) expect(projectsOf(spec), spec).toEqual([...tiers]);
  for (const spec of LOGIC) expect(projectsOf(spec), spec).toEqual(["logic"]);
  const listed = [...ROUTED.map(({ spec }) => spec), ...LOGIC];
  for (const file of files.filter((name) => !listed.includes(name))) {
    const projects = named(file, ALONE) ? ["alone"] : named(file, FIRST_RUN) ? ["firstrun", "firstrun-xs"] : ["lg"];
    expect(projectsOf(file), `${file}, which no list names`).toEqual(projects);
  }
});
