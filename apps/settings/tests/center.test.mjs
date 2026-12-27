import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { transformWithEsbuild } from "vite";
import { isValidElement } from "react";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { code } = await transformWithEsbuild(
  readFileSync(new URL("../src/ControlCenter.tsx", import.meta.url), "utf8"),
  "ControlCenter.tsx", { format: "cjs", jsx: "automatic" },
);

function* children(node) {
  if (Array.isArray(node)) {
    for (const child of node) yield* children(child);
  } else if (isValidElement(node)) {
    yield node;
    yield* children(node.props.children);
  }
}

test("dragging brightness only queues the final position behind an outstanding monitor write", async () => {
  const writes = [];
  let done;
  const native = {
    invoke(command, args) {
      assert.equal(command, "control_action");
      assert.equal(args.action, "brightness");
      writes.push(args.value);
      return new Promise(resolve => { done = resolve; });
    },
  };
  const mocks = {
    react: { useState: v => [v, () => {}], useEffect() {}, useRef: current => ({ current }) },
    "@tauri-apps/api/core": native,
    "@tauri-apps/api/window": { getCurrentWindow: () => ({}) },
    "./controls.css": {},
  };
  const mod = {};
  new Function("module", "require", "navigator", code)(mod, id => mocks[id] ?? require(id), { language: "ru" });
  const controls = [...children(mod.exports.Controls())];
  const sliders = controls.filter(n => n.type === "input");
  assert.deepEqual(sliders.map(s => s.props["aria-label"]), ["Громкость", "Яркость"]);
  assert.ok(sliders.every(s => s.props.disabled));
  for (const valueAsNumber of [75, 70, 65, 60]) sliders[1].props.onChange({target: {valueAsNumber}});
  assert.deepEqual(writes, [75]);
  done(75);
  await Promise.resolve();
  assert.deepEqual(writes, [75, 60]);
  done(60);
});
