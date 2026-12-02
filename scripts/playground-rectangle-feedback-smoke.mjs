import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { serveRepository } from "./browser-test-server.mjs";
import { playgroundLaunchOptions } from "./playground-browser-support.mjs";
import { createPyodideResourceCache } from "./pyodide-resource-cache.mjs";

const root = path.resolve(fileURLToPath(new URL("../", import.meta.url)));
const output = path.resolve(root, process.env.NOON_FEEDBACK_ARTIFACTS ?? "browser-smoke-artifacts/rectangle-feedback");
const example = "showcase-cuda-transpose";
const target = 1.25;
const comment = "Brighten the CUDA subtitle so it is easier to read. Keep its position and the surrounding labels.";

await mkdir(output, { recursive: true });
const server = await serveRepository(root, 0);
let browser;
try {
  browser = await chromium.launch(playgroundLaunchOptions("chromium"));
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const cache = createPyodideResourceCache(await readFile(path.join(root, "web/python-worker.js"), "utf8"));
  await cache.install(context);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", error => errors.push(String(error)));
  const response = await page.goto(`${server.baseUrl}/web/index.html?catalog=showcase&example=${example}`);
  assert.ok(response?.ok(), "playground did not load");
  await page.waitForFunction(id => {
    const patch = document.querySelector("#patch-status");
    if (patch?.dataset.state === "error") throw new Error(patch.value);
    return patch?.dataset.state === "applied" && patch.dataset.exampleId === id &&
      window.__noonExampleGallery?.runInFlight === false;
  }, example, { timeout: 120_000 });
  console.log("CUDA lesson loaded in the real playground.");

  const controls = page.locator(".playback-controls");
  if (await controls.getAttribute("data-playing") === "true") await page.locator(".playback-toggle").click();
  await page.waitForFunction(() => {
    const controls = document.querySelector(".playback-controls");
    return controls?.dataset.playing === "false" && controls.dataset.busy === "false";
  });
  async function seek(time) {
    await page.locator(".playback-scrubber").evaluate((input, seconds) => {
      input.value = String(seconds);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }, time);
    await page.waitForFunction(seconds => {
      const controls = document.querySelector(".playback-controls");
      return controls?.dataset.busy === "false" && Math.abs(Number(controls.dataset.elapsedSeconds) - seconds) < 0.02;
    }, time);
  }
  await seek(target);

  const original = await page.locator("#python-scene-source").inputValue();
  const subtitleLine = original.split("\n").findIndex(line =>
    line.includes('meta = label("CUDA shared-memory transpose')) + 1;
  const inspect = page.getByRole("button", { name: "Inspect", exact: true });
  await inspect.click();
  const inspector = page.getByRole("region", { name: "Scene inspection" });
  const inspectTarget = page.locator("#scene-inspection-target");
  await inspectTarget.waitFor();
  const inspectBox = await inspectTarget.boundingBox();
  // The subtitle is centered at world y=3.14 in the eight-unit frame.
  await inspectTarget.click({ position: { x: inspectBox.width / 2, y: inspectBox.height * (0.5 - 3.14 / 8) } });
  await inspector.getByRole("list", { name: "Selected object hierarchy" }).waitFor();
  assert.ok((await inspector.innerText()).includes("Frame 1.25 s"));
  assert.ok((await inspector.innerText()).includes("Bounds"));
  await inspector.getByRole("button", { name: new RegExp(`line ${subtitleLine}$`, "i") }).click();
  assert.ok((await page.locator("#python-scene-source").evaluate(textarea => {
    const { from, to } = textarea.editorView.state.selection.main;
    return textarea.value.slice(from, to);
  })).includes("CUDA shared-memory transpose"));
  await inspect.click();
  await inspector.waitFor({ state: "hidden" });

  console.log("The inspector read the paused subtitle and opened its Python call site.");
  await page.locator("#auto-run").uncheck();
  const editor = page.locator("#scene-editor-panel .cm-content");
  await editor.click();
  await editor.press("ControlOrMeta+End");
  await page.keyboard.insertText("\n# Unapplied editorial note\n");
  const draft = await page.locator("#python-scene-source").inputValue();
  assert.notEqual(draft, original);
  const runGeneration = await page.evaluate(() => window.__noonExampleGallery.generationDiagnostics.runGeneration);
  await page.locator("#auto-run").evaluate(input => { input.checked = true; });

  await page.locator("#preview-comment").click();
  const panel = page.getByRole("region", { name: "Frame feedback" });
  const stage = page.locator(".canvas-frame .noon-feedback-image");
  const capturedImage = stage.getByAltText("Frozen frame from the displayed Noon Run");
  await panel.waitFor();
  await page.waitForFunction(() => {
    const status = document.querySelector(".noon-feedback-status");
    if (status?.dataset.error === "true") throw new Error(status.textContent);
    return status?.textContent.startsWith("Paused at ");
  });
  assert.equal(await page.getByRole("dialog").count(), 0);
  const bounds = await capturedImage.evaluate(image => {
    const box = image.getBoundingClientRect();
    const scale = Math.min(box.width / image.naturalWidth, box.height / image.naturalHeight);
    const width = scale * image.naturalWidth, height = scale * image.naturalHeight;
    return { x: box.left + (box.width - width) / 2, y: box.top + (box.height - height) / 2, width, height };
  });
  await page.mouse.click(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  assert.equal(await stage.locator(".noon-feedback-mark").getAttribute("data-shape"), "point");
  // Drag backwards to check that the source coordinates stay aligned to the image.
  await page.mouse.move(bounds.x + bounds.width * 0.82, bounds.y + bounds.height * 0.135);
  await page.mouse.down();
  await page.mouse.move(bounds.x + bounds.width * 0.18, bounds.y + bounds.height * 0.08, { steps: 5 });
  await page.mouse.up();
  const field = panel.getByRole("textbox", { name: "Comment" });
  assert.equal(await field.evaluate(text => text === document.activeElement), true);
  await field.fill(comment);
  await page.screenshot({ path: path.join(output, "selection.png") });
  assert.deepEqual(await panel.getByRole("button").allTextContents(), ["Cancel", "Add to source"]);
  await panel.getByRole("button", { name: "Add to source" }).click();
  await panel.waitFor({ state: "hidden" });
  await stage.waitFor({ state: "hidden" });
  const annotated = await page.locator("#python-scene-source").inputValue();
  assert.ok(annotated.startsWith(draft), "feedback must preserve unapplied editor changes");
  assert.ok(annotated.includes(`# Noon feedback at ${target} s\n# Rectangle`));
  assert.ok(annotated.includes(`# ${comment}`));
  const note = annotated.slice(draft.length).trim();
  assert.ok(note.split("\n").every(line => line.startsWith("#")));
  const sourceHash = createHash("sha256").update(original).digest("hex");
  assert.ok(note.includes(`# Displayed source SHA-256 ${sourceHash}`));
  const coordinates = /# Rectangle on the frame \(normalized\) x=([\d.]+) y=([\d.]+) width=([\d.]+) height=([\d.]+)/.exec(note);
  assert.ok(coordinates, "missing rectangle coordinates");
  const expected = [0.18, 0.08, 0.64, 0.055];
  assert.ok(expected.every((value, i) => Math.abs(Number(coordinates[i + 1]) - value) < 0.01),
    `rectangle misaligned in ${coordinates[0]}`);
  const hints = note.split("\n").filter(line => line.startsWith("# Object hint "));
  assert.ok(hints.length <= 4);
  assert.ok(hints.some(line => line.includes('Text("CUDA shared-memory transpose') &&
    line.includes(`Python line ${subtitleLine}`)), `missing subtitle source hint in ${note}`);
  const pendingSource = page.waitForEvent("download");
  await page.getByRole("button", { name: "Save .py" }).click();
  await (await pendingSource).saveAs(path.join(output, "annotated.py"));
  assert.equal(await readFile(path.join(output, "annotated.py"), "utf8"), annotated);
  assert.equal(await capturedImage.getAttribute("src"), null);
  assert.equal(await controls.getAttribute("data-playing"), "false");
  assert.equal(await page.getByRole("button", { name: "Review correction" }).count(), 0);
  assert.equal(await page.evaluate(() => window.__noonExampleGallery.generationDiagnostics.runGeneration), runGeneration,
    "adding and saving feedback must leave Auto-run idle");
  await page.locator(".playback-toggle").click();
  await page.waitForFunction(() => document.querySelector(".playback-controls")?.dataset.playing === "true");
  console.log(`Saved the rectangle comment in the Python source at ${target} s and resumed playback.`);

  await page.locator("#auto-run").uncheck();
  await page.locator("#python-scene-source").evaluate(textarea => {
    textarea.value = [
      "from noon import *",
      "class MovingLabel(Scene):",
      "    def construct(self):",
      '        label = Text("A moving label", font_size=54)',
      '        anchor = Text("Anchor", font_size=26, color=YELLOW).move_to((5.7, 0, 0))',
      '        cover = Rectangle(width=2, height=0.85, stroke_width=0).set_fill(BLUE, opacity=1).move_to((-4.6, 0, 0))',
      "        self.add(anchor)",
      "        self.add(label, cover)",
      "        self.play(label.animate.shift(12 * RIGHT), cover.animate.shift(10.3 * RIGHT), run_time=2, rate_func=linear)",
      "        self.wait(0.2)",
    ].join("\n");
    textarea.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await page.locator("#replace-scene").click();
  await page.waitForFunction(priorRun => {
    const patch = document.querySelector("#patch-status");
    if (patch?.dataset.state === "error") throw new Error(patch.value);
    return patch?.dataset.state === "applied" && Number(patch.dataset.runGeneration) > priorRun &&
      window.__noonExampleGallery?.runInFlight === false;
  }, runGeneration);
  await inspect.click();
  await inspectTarget.waitFor();
  await seek(1);
  const box = await inspectTarget.boundingBox();
  await inspectTarget.click({ position: { x: box.width * 0.92, y: box.height / 2 } });
  const clipping = inspector.getByText("Text bounds extend past the displayed frame.", { exact: true });
  await clipping.waitFor();
  const sourceLine = inspector.getByRole("button", { name: "Line 4", exact: true });
  await sourceLine.waitFor();
  const overlap = inspector.locator("dd").filter({ hasText: "Bounds overlap another label." });
  await overlap.getByRole("button", { name: "Line 5", exact: true }).click();
  assert.match(await page.locator("#python-scene-source").evaluate(textarea => {
    const { from, to } = textarea.editorView.state.selection.main;
    return textarea.value.slice(from, to);
  }), /anchor = Text/);
  await page.screenshot({ path: path.join(output, "text-overlap.png") });
  await seek(0);
  await clipping.waitFor({ state: "hidden" });
  await inspectTarget.click({ position: { x: box.width / 2, y: box.height / 2 } });
  await sourceLine.waitFor();
  assert.equal(await clipping.count(), 0);
  assert.equal(await overlap.count(), 0);
  console.log("The inspector flagged clipping and linked the overlapping label, then cleared both after scrubbing back.");

  const anchorLine = inspector.getByRole("button", { name: "Line 5", exact: true });
  const smallText = inspector.getByText(/CSS px in this preview\. May be hard to read/);
  async function selectAt(x) {
    const current = await inspectTarget.boundingBox();
    await inspectTarget.click({ position: { x: current.width * x, y: current.height / 2 } });
  }
  await selectAt(0.9);
  await smallText.waitFor();
  await page.screenshot({ path: path.join(output, "small-text.png") });
  const viewRevision = await page.evaluate(async () =>
    (await window.__noonExampleGallery.executionState()).presentationReceipt.viewRevision);
  await page.locator("#preview-fullscreen").click();
  await page.waitForFunction(async revision => document.fullscreenElement === document.querySelector(".preview-pane") &&
    (await window.__noonExampleGallery.executionState()).presentationReceipt?.viewRevision > revision, viewRevision);
  await smallText.waitFor({ state: "hidden" });
  await selectAt(0.9);
  await anchorLine.waitFor();
  assert.equal(await smallText.count(), 0);
  await page.screenshot({ path: path.join(output, "small-text-fullscreen.png") });
  console.log("The same paused label was flagged in the smaller preview and passed in fullscreen.");

  const coverage = inspector.locator("dd").filter({ hasText: /covers the visible bounds|may cover part/ });
  await seek(1.8);
  await selectAt(0.93);
  await anchorLine.waitFor();
  await coverage.getByRole("button", { name: "Line 6", exact: true }).waitFor();
  assert.match(await coverage.innerText(), /may cover part of this label/);
  await page.screenshot({ path: path.join(output, "text-partly-covered.png") });
  await seek(2.1);
  await selectAt(0.9);
  await coverage.getByRole("button", { name: "Line 5", exact: true }).waitFor();
  assert.match(await coverage.innerText(), /covers the visible bounds of a label/);
  await page.screenshot({ path: path.join(output, "text-fully-covered.png") });
  await seek(0);
  await coverage.waitFor({ state: "hidden" });
  await selectAt(0.9);
  await anchorLine.waitFor();
  assert.equal(await coverage.count(), 0);
  console.log("The inspector linked the foreground cover and the hidden label, then cleared the warning after scrubbing back.");

  await page.locator("#preview-fullscreen").click();
  await page.waitForFunction(() => document.fullscreenElement === null);
  await page.setViewportSize({ width: 390, height: 844 });
  const overflow = await page.locator(".preview-head").evaluate(header => {
    const bounds = header.getBoundingClientRect();
    return [...header.querySelectorAll("button:not([hidden])")].filter(button => {
      const rect = button.getBoundingClientRect();
      return rect.left < bounds.left || rect.right > bounds.right;
    }).map(button => button.textContent);
  });
  assert.deepEqual(overflow, [], "all preview actions must fit at phone width");
  assert.deepEqual(errors, []);
} finally {
  await browser?.close();
  await server.close();
}
