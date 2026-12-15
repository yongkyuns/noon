import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium, webkit } from "playwright";
import { PNG } from "pngjs";

import { serveRepository } from "../../../scripts/browser-test-server.mjs";
import { browserArgs } from "../../../scripts/manim-raster-support.mjs";

const webRoot = resolve(process.env.NOON_SKETCH_WEB_ROOT ?? fileURLToPath(new URL("../web", import.meta.url)));
const server = await serveRepository(webRoot, 0);
let browser;
const equations = process.env.NOON_SKETCH_EQUATIONS === "1";
const useWebKit = process.env.NOON_SKETCH_BROWSER === "webkit";

async function openSketch(viewport, { hasTouch = false, colorScheme = "light", acceptDownloads = true, init } = {}) {
  const page = await browser.newPage({
    viewport,
    deviceScaleFactor: 2,
    colorScheme,
    hasTouch,
    acceptDownloads,
  });
  if (init) await page.addInitScript(init);
  page.on("pageerror", (error) => browserErrors.push(error.message));
  await page.goto(`${server.baseUrl}/index.html`);
  await page.locator("#startup[hidden]").waitFor({ state: "attached" });
  await expectViewport(page, viewport);
  const center = Math.floor(viewport.height / 2);
  await expectFrame(page, {
    x: Math.floor(viewport.width / 2), y: center, width: 1, height: viewport.height - center - 6,
  }, frame => pixel(frame, 0, 0) !== pixel(frame, 0, frame.height - 1),
    "Noon Sketch initialized but did not paint its artboard");
  return page;
}

async function expectViewport(page, { width, height }) {
  await page.waitForFunction(({ width, height }) => {
    const canvas = document.querySelector("#sketch");
    return canvas.clientWidth === width && canvas.clientHeight === height
      && canvas.width === canvas.clientWidth * devicePixelRatio
      && canvas.height === canvas.clientHeight * devicePixelRatio
      && devicePixelRatio === 2;
  }, { width, height });
}

const browserErrors = [];

async function capture(page, clip) {
  if (useWebKit && clip) {
    // Crop the presented frame locally so WebKit does not capture the
    // WebGPU surface through a separate clipped screenshot path.
    const full = PNG.sync.read(await page.screenshot({ scale: "css" }));
    const region = new PNG({ width: clip.width, height: clip.height });
    PNG.bitblt(full, region, clip.x, clip.y, clip.width, clip.height, 0, 0);
    return region;
  }
  return PNG.sync.read(await page.screenshot({ scale: "css", clip }));
}

function pixel(image, x, y) {
  const i = (y * image.width + x) * 4;
  return image.data.readUInt32BE(i);
}

async function expectFrame(page, clip, predicate, label) {
  const limit = Date.now() + 5_000;
  do {
    const frame = await capture(page, clip);
    if (predicate(frame)) return frame;
  } while (Date.now() < limit);
  assert.fail(label);
}

async function graphicsRecoverySmoke() {
  const page = await openSketch({ width: 1100, height: 720 }, {
    init: () => {
      const setItem = Storage.prototype.setItem;
      window.rejectSketchRecovery = true;
      Storage.prototype.setItem = function (key, value) {
        if (key === "noon-sketch-recovery" && window.rejectSketchRecovery) {
          throw new DOMException("Test recovery storage is full", "QuotaExceededError");
        }
        return setItem.call(this, key, value);
      };
      const requestDevice = GPUAdapter.prototype.requestDevice;
      window.sketchDevices = [];
      GPUAdapter.prototype.requestDevice = async function (...args) {
        if (window.rejectSketchDevice) throw new Error("Test adapter allocation refused");
        const device = await requestDevice.apply(this, args);
        window.sketchDevices.push(device);
        return device;
      };
    },
  });
  const canvas = page.locator("#sketch");
  const control = (name) => canvas.getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const retry = page.getByRole("button", { name: "Retry graphics" });
  const recoveryWarning = "The recovery copy could not be updated. Save the drawing after graphics restarts.";
  const center = { x: 550, y: 360, width: 8, height: 8 };

  try {
    const blank = await capture(page, center);
    await canvas.focus();
    await page.keyboard.press("r");
    await page.keyboard.press("Enter");
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    const authored = await expectFrame(page, center, frame => !frame.data.equals(blank.data),
      "the rectangle did not paint before device loss");
    await page.mouse.move(550, 360);
    await page.mouse.down();
    await page.mouse.move(760, 360, { steps: 6 });
    await expectFrame(page, center, frame => frame.data.equals(blank.data), "the drag did not preview");
    const reason = await page.evaluate(async () => {
      const device = window.sketchDevices.at(-1);
      device.destroy();
      return (await device.lost).reason;
    });
    assert.equal(reason, "destroyed");
    await retry.waitFor({ state: "visible" });
    await page.getByRole("status").filter({ hasText: recoveryWarning }).waitFor({ state: "visible" });
    await page.mouse.up();
    assert.equal(await retry.evaluate(button => button === document.activeElement), true);
    await page.evaluate(() => { window.rejectSketchDevice = true; });
    await page.keyboard.press("Enter");
    await page.getByText(`Sketch could not restart graphics. Try again. ${recoveryWarning}`, { exact: true })
      .waitFor({ state: "visible" });
    await page.evaluate(() => {
      window.rejectSketchDevice = false;
      window.rejectSketchRecovery = false;
    });
    assert.equal(await retry.evaluate(button => button === document.activeElement), true);
    await page.keyboard.press("Enter");
    await page.locator("#startup[hidden]").waitFor({ state: "attached" });
    await expectViewport(page, { width: 1100, height: 720 });
    assert.equal(await page.evaluate(() => window.sketchDevices.length), 2);
    assert.equal(await canvas.evaluate(node => node === document.activeElement), true);
    await expectFrame(page, center, frame => frame.data.equals(authored.data),
      "the replacement device did not paint the committed rectangle at its original position");
    await activate("Undo draw rectangle");
    await expectFrame(page, center, frame => frame.data.equals(blank.data), "the open drawing lost its undo history");
    await activate("Redo draw rectangle");
    await expectFrame(page, center, frame => frame.data.equals(authored.data), "redo after graphics recovery did not repaint");
  } finally {
    await page.close();
  }
}

async function touchSmoke() {
  const clip = { x: 70, y: 300, width: 250, height: 200 };
  const page = await openSketch({ width: 320, height: 750 }, { hasTouch: true });
  const input = await page.context().newCDPSession(page);
  const touch = (type, point) => input.send("Input.dispatchTouchEvent", {
    type,
    touchPoints: point === undefined ? [] : [{ id: 1, x: point[0], y: point[1] }],
  });
  const original = (image) => pixel(image, 80, 58);
  const destination = (image) => pixel(image, 193, 127);

  try {
    await page.touchscreen.tap(160, 105);
    const openDrawing = page.locator("#sketch").getByText("Open drawing…", { exact: true });
    await openDrawing.waitFor({ state: "attached" });
    await page.keyboard.press("Escape");
    await openDrawing.waitFor({ state: "detached" });

    const empty = await capture(page, clip);
    await touch("touchStart", [108, 326]);
    await touch("touchMove", [229, 409]);
    await expectFrame(page, clip, (frame) => !frame.data.equals(empty.data), "drawing outline did not appear");
    await touch("touchEnd");
    const drawn = await expectFrame(page, clip, (frame) => original(frame) !== destination(frame)
      && original(frame) !== original(empty), "the rectangle fill never appeared");
    const fill = original(drawn);
    assert.notEqual(destination(drawn), fill, "the destination must start empty");

    await touch("touchStart", [175, 366]);
    await touch("touchMove", [219, 398]);
    await expectFrame(page, clip, (frame) => !frame.data.equals(drawn.data), "move preview did not appear");
    await touch("touchMove", [240, 438]);
    await expectFrame(page, clip, (frame) => destination(frame) === fill, "touch preview did not reach the destination");
    await touch("touchCancel");
    await expectFrame(page, clip, (frame) => frame.data.equals(drawn.data), "touch cancellation did not restore the rectangle");

    await touch("touchStart", [175, 366]);
    await touch("touchMove", [218, 391]);
    await expectFrame(page, clip, (frame) => !frame.data.equals(drawn.data), "the next touch could not acquire the rectangle");
    await touch("touchMove", [240, 426]);
    await expectFrame(page, clip, (frame) => destination(frame) === fill, "the second touch did not preview at the destination");
    await touch("touchEnd");
    await expectFrame(page, clip, (frame) => destination(frame) === fill && original(frame) === original(empty),
      "the second touch did not commit the move");

    const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
    const activate = async (name) => {
      await control(name).focus();
      await page.keyboard.press("Enter");
    };
    await activate("Animate");
    await activate("Reveal");
    await control("Undo add animation").waitFor({ state: "attached" });
    await activate("Timeline");
    const timing = control("Edit Reveal start (s)");
    await timing.waitFor({ state: "attached" });
    await activate("View");
    await activate("Source");
    const source = control("Copy Python");
    await source.waitFor({ state: "attached" });
    await timing.waitFor({ state: "detached" });
    await page.touchscreen.tap(210, 105);
    const slider = page.locator('#sketch [role="slider"][aria-label="Preview"]');
    await slider.waitFor({ state: "attached" });
    await source.waitFor({ state: "detached" });
    const { nodes } = await input.send("Accessibility.getFullAXTree");
    assert.ok(nodes.some((node) => !node.ignored && node.role?.value === "slider" && node.name?.value === "Preview"),
      "the preview scrubber is missing its name in Chromium's accessibility tree");
    await expectFrame(page, clip, (frame) => destination(frame) !== fill, "narrow preview did not start at zero");
    await control("Preview end").focus();
    await page.keyboard.press("Enter");
    await expectFrame(page, clip, (frame) => destination(frame) === fill, "narrow preview could not seek to the end");
    await slider.focus();
    await page.keyboard.press("Home");
    await expectFrame(page, clip, (frame) => destination(frame) !== fill, "narrow preview could not rewind");
    await activate("Return to layout");
    await source.waitFor({ state: "attached" });
  } finally {
    await page.close();
  }
}

async function panelSmoke() {
  const clip = { x: 300, y: 240, width: 360, height: 220 };
  const panel = { x: 860, y: 70, width: 225, height: 185 };
  const menu = { x: 645, y: 75, width: 110, height: 160 };
  const page = await openSketch({ width: 1100, height: 720 });
  const view = { x: 681, y: 44 };
  const original = (image) => pixel(image, 118, 75);
  const destination = (image) => pixel(image, 292, 92);
  const toggleView = async (closed, label, y) => {
    const item = page.locator("#sketch").getByText(label, { exact: true }).and(page.locator(":enabled"));
    await page.mouse.click(view.x, view.y);
    await item.waitFor({ state: "attached" });
    await expectFrame(page, menu, (frame) => !frame.data.equals(closed.data), "View did not open");
    await page.mouse.click(view.x + 12, y);
    await item.waitFor({ state: "detached" });
    await expectFrame(page, menu, (frame) => frame.data.equals(closed.data), "View did not close");
  };

  try {
    const empty = await capture(page, clip);
    await page.mouse.move(360, 280);
    await page.mouse.down();
    await page.mouse.move(535, 388, { steps: 4 });
    await expectFrame(page, clip, (frame) => !frame.data.equals(empty.data), "mouse drawing outline did not appear");
    await page.mouse.up();
    const drawn = await expectFrame(page, clip, (frame) => original(frame) !== original(empty), "mouse draw did not commit");
    const fill = original(drawn);

    await page.keyboard.down("Space");
    await page.mouse.move(450, 325);
    await page.mouse.down();
    await page.mouse.move(572, 350, { steps: 4 });
    const atDestination = (frame) => destination(frame) === fill && original(frame) === original(empty);
    await expectFrame(page, clip, atDestination,
      "Space-drag did not pan the selected object");
    await page.mouse.up();
    await page.keyboard.up("Space");
    const panned = await expectFrame(page, clip, atDestination, "the final pan did not paint");

    const panelClosed = await capture(page, panel);
    const menuClosed = await capture(page, menu);
    const fillControl = page.locator("#sketch").getByText("Rectangle fill", { exact: true })
      .and(page.locator('[aria-description="Iris"]'));
    const panelVisible = (frame) => pixel(frame, 218, 102) === 0xf3edf7ff;
    await toggleView(menuClosed, "Properties", 189);
    await fillControl.waitFor({ state: "attached" });
    await expectFrame(page, panel, panelVisible, "Properties did not finish opening");
    await expectFrame(page, clip, (frame) => frame.data.equals(panned.data), "opening Properties changed the canvas");
    await toggleView(menuClosed, "Focus canvas", 90);
    await fillControl.waitFor({ state: "detached" });
    await expectFrame(page, panel, (frame) => frame.data.equals(panelClosed.data), "Focus canvas did not hide Properties");
    await expectFrame(page, clip, (frame) => frame.data.equals(panned.data), "Focus canvas changed the canvas");
    await toggleView(menuClosed, "Focus canvas", 90);
    await fillControl.waitFor({ state: "attached" });
    await expectFrame(page, panel, panelVisible, "leaving Focus canvas did not restore Properties");
    await expectFrame(page, clip, (frame) => frame.data.equals(panned.data), "restoring Properties changed the canvas");

    const control = name => page.locator("#sketch").getByText(name, { exact: true });
    const activate = async name => {
      await control(name).focus();
      await page.keyboard.press("Enter");
    };
    const showPanel = async name => {
      await activate("View");
      await activate(name);
    };
    const sceneSelection = control("Rectangle 1").and(page.locator('[aria-pressed="true"]'));
    const source = control("Copy Python");
    await showPanel("Scene");
    await sceneSelection.waitFor({ state: "attached" });
    await fillControl.waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => frame.data.equals(panned.data), "two panels changed the panned canvas");

    const compact = { width: 390, height: 750 };
    await page.setViewportSize(compact);
    await expectViewport(page, compact);
    await sceneSelection.waitFor({ state: "attached" });
    await fillControl.waitFor({ state: "detached" });
    await showPanel("Source");
    await source.waitFor({ state: "attached" });
    await sceneSelection.waitFor({ state: "detached" });
    await showPanel("Source");
    await source.waitFor({ state: "detached" });
    await sceneSelection.waitFor({ state: "detached" });

    const wide = { width: 1100, height: 720 };
    await page.setViewportSize(wide);
    await expectViewport(page, wide);
    await sceneSelection.waitFor({ state: "attached", timeout: 4000 });
    await fillControl.waitFor({ state: "attached", timeout: 4000 });
    await source.waitFor({ state: "detached" });
    await expectFrame(page, clip, frame => frame.data.equals(panned.data),
      "changing the compact panel changed the panned canvas or selection");

    await page.mouse.click(1055, 677); // Fit frame
    await expectFrame(page, clip, (frame) => frame.data.equals(drawn.data),
      "Fit frame did not restore the selected drawing after Space-drag");

    await page.mouse.move(446, 334);
    await page.mouse.down();
    await page.mouse.move(570, 360, { steps: 4 });
    await expectFrame(page, clip, (frame) => destination(frame) === fill, "mouse drag did not preview at the destination");
    const resized = { width: 1000, height: 720 };
    await page.setViewportSize(resized);
    await expectViewport(page, resized);
    await page.mouse.up();
    const restored = { width: 1100, height: 720 };
    await page.setViewportSize(restored);
    await expectViewport(page, restored);
    await expectFrame(page, clip, (frame) => frame.data.equals(drawn.data),
      "resizing during a move did not restore the original selected drawing");
  } finally {
    await page.close();
  }
}

async function accessibilitySmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const input = await page.context().newCDPSession(page);
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };

  try {
    await control("Rectangle").waitFor({ state: "attached" });
    const { nodes } = await input.send("Accessibility.getFullAXTree");
    for (const name of ["Select", "Rectangle", "Circle", "More shapes", "Freehand", "Text", "Pan view", "View", "Drawing files", "Preview drawing", "Fit frame"]) {
      assert.ok(nodes.some((node) => !node.ignored && node.role?.value === "button" && node.name?.value === name),
        `${name} is missing from Chromium's accessibility tree`);
    }
    assert.equal(await control("Rectangle").getAttribute("aria-keyshortcuts"), "R");
    assert.equal(await control("Rectangle").getAttribute("aria-pressed"), "true");
    await page.locator("#sketch").focus();
    for (const name of ["Select", "Rectangle", "Circle", "More shapes", "Freehand", "Text", "Pan view"]) {
      await page.keyboard.press("Tab");
      assert.equal(await page.locator(":focus").textContent(), name, "Tab did not follow the canvas controls");
    }
    await page.keyboard.press("Space");
    await page.locator('#sketch button[aria-pressed="true"]').filter({ hasText: "Pan view" })
      .waitFor({ state: "attached" });
    assert.equal(await control("Rectangle").getAttribute("aria-pressed"), "false");

    await activate("Rectangle");
    await control("Rectangle").and(page.locator('[aria-pressed="true"]')).waitFor({ state: "attached" });
    await page.mouse.move(360, 280);
    await page.mouse.down();
    await page.mouse.move(535, 388, { steps: 4 });
    await page.screenshot();
    await page.mouse.up();
    await control("Select").and(page.locator('[aria-pressed="true"]')).waitFor({ state: "attached" });

    await activate("View");
    await activate("Properties");
    await control("Rectangle fill").and(page.locator('[aria-description="Iris"]')).waitFor({ state: "attached" });
    assert.equal(await control("Rectangle fill").count(), 1, "a static label appeared as a second control");
    await activate("Rectangle fill");
    await activate("Mint");
    await control("Mint").waitFor({ state: "detached" });
    const fill = (name) => control("Rectangle fill").and(page.locator(`[aria-description="${name}"]`));
    await fill("Mint").waitFor({ state: "attached" });
    await activate("Undo change fill");
    await fill("Iris").waitFor({ state: "attached" });
    await activate("Redo change fill");
    await fill("Mint").waitFor({ state: "attached" });

    const clip = { x: 300, y: 240, width: 360, height: 220 };
    const original = (frame) => pixel(frame, 118, 75);
    const destination = (frame) => pixel(frame, 292, 92);
    const beforeMove = await capture(page, clip);
    const mint = original(beforeMove);
    await page.mouse.move(440, 330);
    await page.mouse.down();
    await page.mouse.move(568, 355, { steps: 4 });
    await expectFrame(page, clip, (frame) => destination(frame) === mint, "move preview did not reach the destination");
    await control("Undo change fill").waitFor({ state: "attached" });
    await page.mouse.up();
    await control("Undo move object").waitFor({ state: "attached" });

    const command = process.platform === "darwin" ? "Meta" : "Control";
    assert.equal(await control("Undo move object").getAttribute("aria-keyshortcuts"), `${command}+Z`);
    await page.keyboard.press(`${command}+z`);
    await control("Redo move object").waitFor({ state: "attached", timeout: 5_000 });
    await expectFrame(page, clip, (frame) => frame.data.equals(beforeMove.data), "one undo did not reverse the whole drag");
    await control("Redo move object").focus();
    assert.equal(await page.locator(":focus").textContent(), "Redo move object");
    await page.keyboard.press(`${command}+Shift+z`);
    await expectFrame(page, clip, (frame) => destination(frame) === mint, "redo did not restore the moved rectangle");

    await page.keyboard.press("Delete");
    await control("Undo delete object").waitFor({ state: "attached" });
    await expectFrame(page, clip, (frame) => destination(frame) !== mint, "the deleted rectangle still appears");
    await page.keyboard.press(`${command}+z`);
    await expectFrame(page, clip, (frame) => destination(frame) === mint, "undo did not restore the deleted rectangle");

    await activate("Drawing files");
    assert.equal(await control("Download drawing").getAttribute("aria-keyshortcuts"), `${command}+S`);
    await control("Download drawing").focus();
    const projectDownload = page.waitForEvent("download", { timeout: 5_000 });
    await page.keyboard.press(`${command}+s`);
    const project = await projectDownload;
    assert.equal(project.suggestedFilename(), "drawing.noon");
    const bytes = await readFile(await project.path());
    await control("Download drawing").waitFor({ state: "detached" });
    await activate("Undo move object");
    const atOriginal = (frame) => original(frame) === mint && destination(frame) !== mint;
    await expectFrame(page, clip, atOriginal, "undo after saving did not change the drawing");

    const chooseProject = async () => {
      await activate("Drawing files");
      assert.equal(await control("Open drawing…").getAttribute("aria-keyshortcuts"), `${command}+O`);
      await control("Open drawing…").focus();
      const fileChooser = page.waitForEvent("filechooser", { timeout: 5_000 });
      await page.keyboard.press(`${command}+o`);
      return fileChooser;
    };
    const openProject = async (buffer) => {
      await (await chooseProject()).setFiles({ name: "restored.noon", mimeType: "application/json", buffer });
      await page.locator('input[type="file"]').waitFor({ state: "detached" });
    };
    await (await chooseProject()).element().dispatchEvent("cancel");
    await page.locator('input[type="file"]').waitFor({ state: "detached" });
    await openProject(Buffer.from('{"version":99}'));
    await control("Done").waitFor({ state: "attached" });
    assert.match(await control("Done").getAttribute("aria-description"), /format version 99/);
    assert.equal(await control("Discard changes and open").count(), 0);
    await activate("Done");
    await control("Done").waitFor({ state: "detached" });
    await expectFrame(page, clip, atOriginal, "an unsupported file replaced the active drawing");

    await openProject(bytes);
    await activate("Keep editing");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await expectFrame(page, clip, atOriginal, "cancelling replacement discarded the unsaved edit");

    await openProject(bytes);
    await activate("Discard changes and open");
    await expectFrame(page, clip, (frame) => destination(frame) === mint && original(frame) !== mint,
      "opening the drawing did not repaint the saved scene");
    await control("Undo move object").waitFor({ state: "detached" });
    await page.mouse.move(588, 345);
    await page.mouse.down();
    await page.mouse.move(460, 320, { steps: 4 });
    await expectFrame(page, clip, atOriginal, "the re-opened object could not be moved");
    await page.mouse.up();
    await control("Undo move object").waitFor({ state: "attached" });

    await activate("View");
    await control("Source").waitFor({ state: "attached" });
    const menu = await input.send("Accessibility.getFullAXTree");
    assert.ok(menu.nodes.some((node) => !node.ignored && node.role?.value === "checkbox" && node.name?.value === "Source"),
      "Source is missing from Chromium's accessibility tree");
    await control("Source").focus();
    await page.keyboard.press("Escape");
    await control("Source").waitFor({ state: "detached" });
    await activate("View");
    await activate("Source");
    await control("Edit File name").waitFor({ state: "attached" });
    await activate("Edit File name");
    await page.locator("input:focus").waitFor({ state: "attached" });
    await page.keyboard.press(process.platform === "darwin" ? "Meta+a" : "Control+a");
    await input.send("Input.imeSetComposition", { text: "練", selectionStart: 1, selectionEnd: 1 });
    await input.send("Input.insertText", { text: "練習.py" });
    await page.locator('#sketch button[aria-description="練習.py"]').waitFor({ state: "attached" });

    const download = page.waitForEvent("download", { timeout: 5_000 });
    await activate("Download .py");
    const file = await download;
    assert.equal(file.suggestedFilename(), "練習.py", "the accessible form did not reach the editor's real IME field");
    const python = await readFile(await file.path(), "utf8");
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin: server.baseUrl });
    await activate("Copy Python");
    await page.waitForFunction(async (expected) => await navigator.clipboard.readText() === expected, python, { timeout: 5000 });
    assert.match(python, /self\.add\(object_1\)/);
    const fillColor = python.match(/fill=Color\(([^)]+)\)/)?.[1].split(", ").map(Number);
    assert.equal(fillColor?.length, 3, "the shared exporter did not emit a solid fill");
    assert.deepEqual(fillColor.map((channel) => Math.round(channel * 255)), [0x58, 0xCC, 0xB5],
      "the accessible fill action did not update the rectangle");
  } finally {
    await page.close();
  }
}

async function recoverySmoke({ hasTouch = false } = {}) {
  const page = await openSketch({ width: 1100, height: 720 }, { hasTouch, acceptDownloads: false });
  const clip = { x: 300, y: 240, width: 360, height: 220 };
  const original = (frame) => pixel(frame, 118, 75);
  const destination = (frame) => pixel(frame, 292, 92);
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const recoveryKey = "noon-sketch-recovery";
  const backup = () => page.evaluate((key) => sessionStorage.getItem(key), recoveryKey);
  try {
    const empty = await capture(page, clip);
    const blank = original(empty);
    await page.mouse.move(360, 280);
    // Deliver travel and release before the browser can run an animation frame.
    await page.locator("#sketch").evaluate((canvas, touch) => {
      const start = { clientX: 360, clientY: 280 };
      const end = { clientX: 535, clientY: 388 };
      if (touch) {
        const initial = new Touch({ ...start, identifier: 1, target: canvas });
        const final = new Touch({ ...end, identifier: 1, target: canvas });
        for (const [type, active, changed] of [
          ["touchstart", [initial], [initial]],
          ["touchmove", [final], [final]],
          ["touchend", [], [final]],
        ]) {
          canvas.dispatchEvent(new TouchEvent(type, {
            bubbles: true, cancelable: true, touches: active, targetTouches: active, changedTouches: changed,
          }));
        }
      } else {
        canvas.dispatchEvent(new PointerEvent("pointerdown", { ...start, bubbles: true, buttons: 1, pointerType: "mouse" }));
        canvas.dispatchEvent(new MouseEvent("mousemove", { ...end, bubbles: true, buttons: 1 }));
        canvas.dispatchEvent(new PointerEvent("pointerup", { ...end, bubbles: true, pointerType: "mouse" }));
        canvas.dispatchEvent(new MouseEvent("mousemove", { clientX: 35, clientY: 175, bubbles: true }));
      }
    }, hasTouch);
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    const drawing = await expectFrame(page, clip, frame => original(frame) !== blank, "the drawing was never committed");
    const fill = original(drawing);
    await activate("Undo draw rectangle");
    await expectFrame(page, clip, frame => original(frame) === blank, "one Undo did not remove the rectangle");
    await activate("Redo draw rectangle");
    await expectFrame(page, clip, frame => original(frame) === fill, "Redo did not restore the rectangle");
    await page.waitForFunction((key) => sessionStorage.getItem(key), recoveryKey);
    const committedBackup = await backup();

    await page.mouse.move(440, 330);
    await page.mouse.down();
    await page.mouse.move(568, 355, { steps: 4 });
    await expectFrame(page, clip, frame => destination(frame) === fill, "move did not preview");
    await page.waitForTimeout(900);
    assert.equal(await backup(), committedBackup, "an uncommitted preview changed the recovery copy");
    await page.keyboard.press("Escape");
    await page.mouse.up();

    // Reload as soon as the nudge publishes, before the autosave delay elapses.
    const beforeReloadKey = "noon-sketch-test-before-reload";
    await page.locator("#sketch").focus();
    await page.locator("#sketch").evaluate((canvas, { recoveryKey, beforeReloadKey }) => {
      const watch = new MutationObserver(() => {
        if (!Array.from(canvas.querySelectorAll("button")).some(button => button.textContent === "Undo move object")) return;
        watch.disconnect();
        sessionStorage.setItem(beforeReloadKey, sessionStorage.getItem(recoveryKey));
        location.reload();
      });
      watch.observe(canvas, { subtree: true, childList: true, characterData: true });
    }, { recoveryKey, beforeReloadKey });
    await Promise.all([
      page.waitForEvent("framenavigated", { predicate: frame => frame === page.mainFrame(), timeout: 5000 }),
      page.keyboard.press("ArrowRight"),
    ]);
    await page.locator("#startup[hidden]").waitFor({ state: "attached" });
    const beforeReload = await page.evaluate(key => sessionStorage.getItem(key), beforeReloadKey);
    assert.equal(beforeReload, committedBackup, "the ordinary autosave already included the nudge");
    const latest = await backup();
    const priorX = JSON.parse(committedBackup).objects[0].transform.translation.x;
    const restoredX = JSON.parse(latest).objects[0].transform.translation.x;
    assert.ok(Math.abs(restoredX - priorX - 0.1) < 1e-6, "reload lost the last committed nudge");
    await control("Restore drawing").waitFor({ state: "attached" });
    await activate("Restore drawing");
    await expectFrame(page, clip, frame => original(frame) === fill && destination(frame) === blank,
      "recovery did not reopen the last committed drawing");
    await activate("Drawing files");
    const download = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const file = await download;
    assert.equal(file.suggestedFilename(), "recovered.noon");
    assert.ok(await file.failure(), "the test must deny the browser download");
    await control("Download drawing").waitFor({ state: "detached" });
    assert.equal(await backup(), latest, "a denied download removed the recovery copy");
  } finally {
    await page.close();
  }
}

async function unreadableDrawingSmoke() {
  const key = "noon-sketch-recovery";
  const original = '{"version":99}';
  const page = await openSketch({ width: 390, height: 760 }, {
    init: () => sessionStorage.setItem("noon-sketch-recovery", '{"version":99}'),
  });
  const canvas = page.locator("#sketch");
  const control = (name) => canvas.getByText(name, { exact: true });
  const backup = () => page.evaluate((key) => sessionStorage.getItem(key), key);
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const command = process.platform === "darwin" ? "Meta" : "Control";
  const open = async (name, buffer, expected) => {
    const chooser = page.waitForEvent("filechooser", { timeout: 5000 });
    await page.keyboard.press(`${command}+o`);
    await (await chooser).setFiles({ name, mimeType: "application/json", buffer });
    await control("Done").waitFor({ state: "attached" });
    const description = await control("Done").getAttribute("aria-description");
    assert.ok(description.includes(name));
    assert.match(description, expected);
    assert.equal(await control("Drawing files").count(), 0, "modal exposed the background toolbar");
    await page.keyboard.press("Escape");
    await control("Done").waitFor({ state: "detached" });
  };
  try {
    const keep = control("Keep recovery copy");
    await keep.waitFor({ state: "attached" });
    assert.match(await keep.getAttribute("aria-description"), /format version 99.*Automatic recovery is paused/s);
    await page.waitForFunction(() => document.activeElement?.textContent === "Keep recovery copy");
    assert.equal(await canvas.locator('[role="dialog"]').getAttribute("aria-modal"), "true");
    await page.keyboard.press("Shift+Tab");
    assert.equal(await page.locator(":focus").textContent(), "Discard recovery copy");
    await page.keyboard.press("Tab");
    assert.equal(await page.locator(":focus").textContent(), "Keep recovery copy");
    await page.keyboard.press("Enter");
    await keep.waitFor({ state: "detached" });
    await canvas.focus();
    await page.keyboard.press("r");
    await page.keyboard.press("Enter");
    await control("Undo draw rectangle").waitFor({ state: "attached" });

    await open("broken.noon", Buffer.from('{"version":'), /incomplete or malformed/);
    const fixture = await readFile(new URL("../examples/rise-over-run.noon", import.meta.url));
    if (equations) {
      const missingFont = Buffer.from(fixture.toString().replace('"font": "Arimo"', '"font": "Noon Missing Test Font"'));
      await open("missing-font.noon", missingFont, /Noon Missing Test Font.*unavailable/);
    } else {
      await open("equations.noon", fixture, /build with equations enabled/);
    }
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    await activate("Drawing files");
    const projectDownload = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const drawing = await projectDownload;
    assert.equal(drawing.suggestedFilename(), "drawing.noon");
    const authored = await readFile(await drawing.path(), "utf8");
    assert.equal(JSON.parse(authored).objects.length, 1, "failed open changed the authored drawing");
    assert.equal(await backup(), original, "saving the new drawing overwrote the protected copy");

    await activate("Drawing files");
    await activate("Recovery copy…");
    const copyDownload = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download recovery copy");
    const copy = await copyDownload;
    assert.equal(copy.suggestedFilename(), "recovered.noon");
    assert.equal(await readFile(await copy.path(), "utf8"), original);
    assert.equal(await backup(), original, "downloading removed the protected copy");

    await activate("Drawing files");
    await activate("Recovery copy…");
    await activate("Discard recovery copy");
    await page.waitForFunction(([key, authored]) => sessionStorage.getItem(key) === authored, [key, authored]);
  } finally {
    await page.close();
  }
}

async function motionSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const command = process.platform === "darwin" ? "Meta" : "Control";
  const clip = { x: 160, y: 240, width: 510, height: 220 };
  const atStart = (frame) => pixel(frame, 258, 75);
  const atFirstEnd = (frame) => pixel(frame, 440, 100);
  const atSecondEnd = (frame) => pixel(frame, 98, 95);
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    const enabled = control(name).and(page.locator(":enabled"));
    await enabled.waitFor({ state: "attached" });
    await enabled.focus();
    await page.keyboard.press("Enter");
  };
  const exportFrame = async () => {
    await activate("Drawing files");
    const download = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download frame PNG");
    const file = await download;
    assert.equal(file.suggestedFilename(), "drawing.png");
    return PNG.sync.read(await readFile(await file.path()));
  };
  const timeValue = (name, seconds) => control(name).and(page.locator(`[aria-description="${seconds}"]`));
  const replaceSingleDigit = async (name, value, finish = "Enter") => {
    await activate(name);
    await page.locator("input:focus").waitFor({ state: "attached" });
    await page.keyboard.press("End");
    await page.keyboard.press("Backspace");
    await page.keyboard.insertText(value);
    await timeValue(name, value).waitFor({ state: "attached" });
    await page.keyboard.press(finish);
  };
  try {
    const initial = await capture(page, clip);
    const blank = atStart(initial);
    await page.mouse.move(360, 280);
    await page.mouse.down();
    await page.mouse.move(535, 388, { steps: 4 });
    await expectFrame(page, clip, frame => !frame.data.equals(initial.data), "the drawing preview did not paint");
    await page.mouse.up();
    const drawn = await expectFrame(page, clip, frame => atStart(frame) !== blank, "the rectangle did not paint");
    const fill = atStart(drawn);
    const layoutImage = await exportFrame();
    assert.deepEqual([layoutImage.width, layoutImage.height], [1280, 720]);
    assert.equal(pixel(layoutImage, 0, 0), 0x000000ff, "PNG did not clear its authored camera frame");

    await activate("Pan view");
    await page.mouse.move(620, 420);
    await page.mouse.down();
    await page.mouse.move(800, 420, { steps: 4 });
    await page.mouse.up();
    await expectFrame(page, clip, frame => atStart(frame) === blank && atFirstEnd(frame) === fill,
      "the inspection pan did not move the displayed shape");
    assert.ok((await exportFrame()).data.equals(layoutImage.data), "the inspection pan changed the PNG");
    await activate("Fit frame");
    await expectFrame(page, clip, frame => atStart(frame) === fill && atFirstEnd(frame) === blank,
      "Fit frame did not restore the inspection camera");
    await activate("Animate");
    await activate("Move");
    await activate("Cancel Move destination");
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    await activate("Animate");
    await activate("Move");
    await control("Move").waitFor({ state: "detached" });
    await page.mouse.click(615, 340);
    await control("Undo add animation").waitFor({ state: "attached", timeout: 5000 });
    await activate("Preview drawing");
    await activate("Preview end");
    await expectFrame(page, clip, frame => atFirstEnd(frame) === fill && atStart(frame) === blank,
      "the Move preview did not reach the canvas destination");
    assert.ok(!(await exportFrame()).data.equals(layoutImage.data), "the PNG ignored the paused Move endpoint");
    await control("Rectangle").waitFor({ state: "detached" });
    await control("Preview drawing").waitFor({ state: "detached" });
    await control("Pan view").and(page.locator(":enabled")).waitFor({ state: "attached" });
    await activate("Preview start");
    await expectFrame(page, clip, frame => atStart(frame) === fill && atFirstEnd(frame) === blank,
      "backward seeking did not restore the Move start");
    assert.ok((await exportFrame()).data.equals(layoutImage.data), "the PNG did not rewind with the drawing");
    const previewTime = control("Preview").and(page.locator('[role="slider"]'));
    await page.locator("#sketch").focus();
    await page.keyboard.down("Space");
    await page.mouse.move(620, 420);
    await page.mouse.down();
    await page.mouse.move(800, 420, { steps: 4 });
    await page.mouse.up();
    await page.keyboard.up("Space");
    await expectFrame(page, clip, frame => atStart(frame) === blank && atFirstEnd(frame) === fill,
      "Space-drag did not pan the paused preview");
    assert.equal(await previewTime.getAttribute("aria-valuenow"), "0", "panning started playback");
    assert.ok((await exportFrame()).data.equals(layoutImage.data), "panning changed the exported frame");
    await activate("Fit frame");
    await expectFrame(page, clip, frame => atStart(frame) === fill && atFirstEnd(frame) === blank,
      "Fit frame did not reset the Preview camera");
    await activate("Return to layout");
    await control("Preview drawing").waitFor({ state: "attached" });

    await activate("Timeline");
    await replaceSingleDigit("Edit Move start (s)", "0.75", "Escape");
    await timeValue("Edit Move start (s)", "0").waitFor({ state: "attached" });
    assert.equal(await control("Undo edit animation").count(), 0, "Escape committed the timing draft");
    await activate("View");
    await activate("Source");
    await control("Copy Python").waitFor({ state: "attached" });
    // Use the canvas with both panels open. Browser accessibility proxies can
    // activate controls even when another drawn panel covers them.
    await page.mouse.click(150, 410); // Move duration
    await page.locator("input:focus").waitFor({ state: "attached" });
    await page.keyboard.press("End");
    await page.keyboard.press("Backspace");
    await page.keyboard.insertText("1.5");
    await timeValue("Edit Move duration (s)", "1.5").waitFor({ state: "attached" });
    await page.keyboard.press("Tab");
    await control("Move easing").and(page.locator(":focus")).waitFor({ state: "attached" });
    await page.keyboard.press("Tab");
    await control("Change destination").and(page.locator(":focus")).waitFor({ state: "attached" });
    await control("Undo edit animation").waitFor({ state: "attached" });
    await activate("View");
    await activate("Source");
    await replaceSingleDigit("Edit Move start (s)", "0.5");
    await activate("Move easing");
    await activate("Linear");
    await timeValue("Move easing", "Linear").waitFor({ state: "attached" });
    await activate("Change destination");
    await control("Cancel Move destination").waitFor({ state: "attached" });
    await control("Change destination").waitFor({ state: "detached" });
    await page.mouse.click(258, 335);
    await control("Undo edit animation").waitFor({ state: "attached", timeout: 5000 });
    await activate("Preview drawing");
    const slider = control("Preview").and(page.locator('[role="slider"]'));
    await slider.and(page.locator('[aria-valuenow="0"][aria-valuemax="2"]')).waitFor({ state: "attached" });
    await page.locator("#sketch").focus();
    await page.keyboard.press("Space");
    await control("Pause preview").waitFor({ state: "attached" });
    await page.waitForFunction(() => {
      const time = Number(document.querySelector('#sketch [role="slider"]')?.getAttribute("aria-valuenow"));
      return time > 0.06 && time < 2;
    });
    const playShortcut = control("Play preview").and(page.locator('[aria-keyshortcuts="Space"]'));
    await slider.focus();
    await page.keyboard.press("Space");
    await playShortcut.waitFor({ state: "attached" });
    assert.ok(await slider.evaluate(element => element === document.activeElement), "Space moved focus from the playhead");
    const paused = await slider.getAttribute("aria-valuenow");
    assert.ok(Number(paused) > 0 && Number(paused) < 2);
    await page.waitForTimeout(120);
    assert.equal(await slider.getAttribute("aria-valuenow"), paused, "the shared preview advanced while paused");
    await activate("Play preview");
    await expectFrame(page, clip, frame => atSecondEnd(frame) === fill && atFirstEnd(frame) === blank,
      "the edited Move did not reach its new destination");
    await slider.and(page.locator('[aria-valuenow="2"][aria-valuemax="2"]')).waitFor({ state: "attached" });
    await control("Play preview").waitFor({ state: "attached" });
    await slider.focus();
    await page.keyboard.press("ArrowLeft");
    await page.waitForFunction(() => {
      const time = Number(document.querySelector('#sketch [role="slider"]')?.getAttribute("aria-valuenow"));
      return time > 0 && time < 2;
    });
    await page.keyboard.press("Home");
    await expectFrame(page, clip, frame => atStart(frame) === fill && atSecondEnd(frame) === blank,
      "keyboard scrubbing did not rewind the rendered scene");
    const compact = { width: 390, height: 640 };
    await page.setViewportSize(compact);
    await expectViewport(page, compact);
    await control("Remove Move").waitFor({ state: "detached" });
    await activate("Preview end");
    await slider.and(page.locator('[aria-valuenow="2"][aria-valuemax="2"]')).waitFor({ state: "attached" });
    await activate("Return to layout");
    await timeValue("Edit Move duration (s)", "1.5").waitFor({ state: "attached" });
    const desktop = { width: 1100, height: 720 };
    await page.setViewportSize(desktop);
    await expectViewport(page, desktop);

    await activate("Remove Move");
    await control("Remove Move").waitFor({ state: "detached" });
    await activate("Undo remove animation");
    await timeValue("Edit Move start (s)", "0.5").waitFor({ state: "attached" });
    await activate("Redo remove animation");
    await control("Remove Move").waitFor({ state: "detached" });
    await activate("Undo remove animation");
    await timeValue("Edit Move start (s)", "0.5").waitFor({ state: "attached" });

    await activate("Undo edit animation");
    await control("Redo edit animation").waitFor({ state: "attached" });
    await activate("Undo edit animation");
    await timeValue("Move easing", "Smooth").waitFor({ state: "attached" });
    await activate("Undo edit animation");
    await timeValue("Edit Move start (s)", "0").waitFor({ state: "attached" });
    await activate("Undo edit animation");
    await timeValue("Edit Move duration (s)", "1").waitFor({ state: "attached" });
    await activate("Animate");
    await activate("Reveal");
    await control("Reveal").waitFor({ state: "detached" });
    const revealAction = "Reveal action, 0 to 1 seconds";
    const moveAction = "Move action, 0 to 1 seconds";
    await control(revealAction).and(page.locator('[aria-pressed="false"]')).waitFor({ state: "attached" });
    await control(moveAction).and(page.locator('[aria-pressed="true"]')).waitFor({ state: "attached" });
    await activate(revealAction);
    await timeValue("Edit Reveal duration (s)", "1").waitFor({ state: "attached" });
    await control("Edit Move duration (s)").waitFor({ state: "detached" });
    await control("Undo add animation").waitFor({ state: "attached" });
    await activate(moveAction);
    await replaceSingleDigit("Edit Move start (s)", "1");
    await control("Move action, 1 to 2 seconds").and(page.locator('[aria-pressed="true"]'))
      .waitFor({ state: "attached" });
    const actions = page.locator("#sketch button").filter({ hasText: /^(Reveal|Move) action,/ });
    assert.deepEqual(await actions.allTextContents(), [revealAction, "Move action, 1 to 2 seconds"]);

    const downloadProject = async () => {
      await page.locator("#sketch").focus();
      const download = page.waitForEvent("download", { timeout: 5000 });
      await page.keyboard.press(`${command}+s`);
      const bytes = await readFile(await (await download).path());
      return bytes;
    };
    const animatedProject = await downloadProject();
    await activate("Preview drawing");
    await expectFrame(page, clip, frame => atStart(frame) === blank && atSecondEnd(frame) === blank,
      "Reveal should hide the rectangle at preview time zero");
    await activate("Preview end");
    await expectFrame(page, clip, frame => atFirstEnd(frame) === fill && atStart(frame) === blank,
      "the Reveal and Move previews did not reach their shared end state");
    await activate("Preview start");
    await expectFrame(page, clip, frame => atFirstEnd(frame) === blank && atStart(frame) === blank,
      "seeking back did not rewind both animations");
    await activate("Return to layout");
    await control("Move action, 1 to 2 seconds").waitFor({ state: "attached" });
    await activate("Timeline");
    await control("Move action, 1 to 2 seconds").waitFor({ state: "detached" });
    await expectFrame(page, clip, frame => atStart(frame) === fill && atSecondEnd(frame) === blank,
      "Layout did not restore the authored drawing independently of preview at time zero");
    await control("Undo edit animation").waitFor({ state: "attached" });
    assert.ok((await downloadProject()).equals(animatedProject), "preview changed the authored project bytes");

    await activate("View");
    await activate("Source");
    const exported = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download .py");
    const source = await readFile(await (await exported).path(), "utf8");
    assert.match(source, /self\.play\(Create\(object_1\), .*\)\s+self\.play\(object_1\.animate\.shift\(/);
    await activate("View");
    await activate("Source");
    await page.locator("#sketch").focus();
    const picker = page.waitForEvent("filechooser", { timeout: 5000 });
    await page.keyboard.press(`${command}+o`);
    await (await picker).setFiles({ name: "animated.noon", mimeType: "application/json", buffer: animatedProject });
    await activate("Discard changes and open");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await control("Undo edit animation").waitFor({ state: "detached" });
    await control("Animate").waitFor({ state: "detached" });
    await activate("Preview drawing");
    await activate("Play preview");
    await slider.and(page.locator('[aria-valuenow="2"][aria-valuemax="2"]')).waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => atFirstEnd(frame) === fill && atStart(frame) === blank,
      "the reopened Reveal followed by Move did not reach its destination");
  } finally {
    await page.close();
  }
}

async function circleSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const clip = { x: 680, y: 275, width: 180, height: 150 };
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const center = (frame) => pixel(frame, 82, 82);
  const corner = (frame) => pixel(frame, 32, 35);
  try {
    const blank = await capture(page, clip);
    await page.locator("#sketch").focus();
    await page.keyboard.press("c");
    await control("Circle").and(page.locator('[aria-pressed="true"][aria-keyshortcuts="C"]'))
      .waitFor({ state: "attached" });
    await page.mouse.move(680, 300);
    await page.mouse.down();
    await page.mouse.move(845, 415, { steps: 4 });
    await expectFrame(page, clip, frame => !frame.data.equals(blank.data), "circle outline did not appear");
    await page.mouse.up();
    await control("Undo draw circle").waitFor({ state: "attached" });
    const drawn = await expectFrame(page, clip, frame => center(frame) !== center(blank), "circle fill did not appear");
    assert.equal(corner(drawn), corner(blank), "corner of circle bounds should be empty");
    await page.mouse.click(712, 310);
    await control("Animate").waitFor({ state: "detached" });
    await page.mouse.click(762, 357);
    await control("Animate").waitFor({ state: "attached" });
    await activate("Undo draw circle");
    await expectFrame(page, clip, frame => frame.data.equals(blank.data), "undo did not remove the circle");
    await activate("Redo draw circle");
    await expectFrame(page, clip, frame => center(frame) === center(drawn), "redo did not restore the circle");

    await activate("View");
    await activate("Scene");
    await control("Scene").waitFor({ state: "detached" });
    await activate("Circle 1");
    const nameField = control("Edit Object name");
    const agent = page.locator("input:focus, textarea:focus");
    await activate("Rename object");
    await agent.waitFor({ state: "attached" });
    await page.keyboard.insertText("Draft name");
    await nameField.and(page.locator('[aria-description="Draft name"]')).waitFor({ state: "attached" });
    await page.keyboard.press("Escape");
    await nameField.waitFor({ state: "detached" });
    assert.equal(await control("Undo rename object").count(), 0);
    await activate("Rename object");
    await agent.waitFor({ state: "attached" });
    await page.keyboard.insertText("Orbit α");
    await nameField.and(page.locator('[aria-description="Orbit α"]')).waitFor({ state: "attached" });
    await page.keyboard.press("Enter");
    await control("Orbit α").waitFor({ state: "attached" });
    await activate("Undo rename object");
    await control("Circle 1").waitFor({ state: "attached" });
    await activate("Redo rename object");
    await control("Orbit α").waitFor({ state: "attached" });

    await activate("Rectangle");
    await control("Rectangle").and(page.locator('[aria-pressed="true"]')).waitFor({ state: "attached" });
    await page.mouse.move(722, 322);
    await page.mouse.down();
    await page.mouse.move(813, 398, { steps: 4 });
    await page.screenshot();
    await page.mouse.up();
    await control("Rectangle 2").waitFor({ state: "attached" });
    await activate("View");
    await activate("Properties");
    const initialOverlap = await expectFrame(page, clip, frame => center(frame) !== center(drawn),
      "the front rectangle did not render over the circle");
    await activate("Rectangle fill");
    await activate("Mint");
    await control("Rectangle fill").and(page.locator('[aria-description="Mint"]'))
      .waitFor({ state: "attached" });
    const inFront = await expectFrame(page, clip,
      frame => center(frame) !== center(initialOverlap) && center(frame) !== center(drawn),
      "the new fill did not render over the circle");
    await activate("Move earlier in scene order");
    const behind = await expectFrame(page, clip, frame => center(frame) !== center(inFront),
      "reordering did not change the paint order of overlapping shapes");
    await control("Move earlier in scene order").and(page.locator(":disabled"))
      .waitFor({ state: "attached" });
    await activate("Undo reorder object");
    await expectFrame(page, clip, frame => center(frame) === center(inFront), "undo did not restore paint order");
    await activate("Redo reorder object");
    await expectFrame(page, clip, frame => center(frame) === center(behind), "redo did not restore the new order");

    await activate("View");
    await activate("Source");
    await control("Download .py").waitFor({ state: "attached" });
    const pending = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download .py");
    const python = await readFile(await (await pending).path(), "utf8");
    assert.match(python, /Circle\(radius=/);
    assert.match(python, /= Rectangle\(/);
    assert.match(python, /# "Orbit α"/);
    assert.ok(python.indexOf("= Rectangle(") < python.indexOf("= Circle("),
      "generated Python did not preserve scene order");
  } finally {
    await page.close();
  }
}

async function duplicateSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const clip = { x: 352, y: 288, width: 132, height: 71 };
  const center = (frame) => pixel(frame, 48, 33);
  const placed = (frame) => pixel(frame, 102, 33);
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };

  try {
    const empty = await capture(page, clip);
    await page.mouse.move(360, 290);
    await page.mouse.down();
    await page.mouse.move(450, 350, { steps: 4 });
    await page.screenshot();
    await page.mouse.up();
    const drawn = await expectFrame(page, clip, frame => center(frame) !== center(empty),
      "the source card did not render");
    assert.equal(await control("Duplicate object").getAttribute("aria-keyshortcuts"), "Shift+D");
    await activate("Duplicate object");
    await control("Undo duplicate object").waitFor({ state: "attached" });
    const coincident = await expectFrame(page, clip, frame => center(frame) !== center(drawn),
      "the copy did not render over the source card");
    await page.keyboard.press("ArrowRight");
    await control("Undo move object").waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => placed(frame) !== placed(coincident),
      "the focused keyboard control did not let the copy move right");
    await activate("Undo move object");
    await control("Undo duplicate object").waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => placed(frame) === placed(coincident),
      "undo did not restore the copy's initial position");
    await activate("Undo duplicate object");
    await expectFrame(page, clip, frame => center(frame) === center(drawn),
      "undo duplicate changed the original drawing");

    await page.mouse.click(400, 321);
    await page.keyboard.press("Shift+D");
    await control("Undo duplicate object").waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => center(frame) !== center(drawn),
      "the keyboard shortcut did not render the coincident copy");
  } finally {
    await page.close();
  }
}

async function groupingSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const roots = async () => {
    await activate("Drawing files");
    const download = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const project = JSON.parse(await readFile(await (await download).path(), "utf8"));
    await control("Download drawing").waitFor({ state: "detached" });
    return project.roots;
  };

  try {
    for (const x of [340, 490, 640]) {
      await activate("Rectangle");
      await page.mouse.move(x, 295);
      await page.mouse.down();
      await page.mouse.move(x + 90, 375, { steps: 4 });
      await page.screenshot();
      await page.mouse.up();
      await control("Select").and(page.locator('[aria-pressed="true"]')).waitFor({ state: "attached" });
    }
    await activate("Select objects to group");
    await control("Group selected objects").and(page.locator(":disabled")).waitFor({ state: "attached" });
    await page.mouse.click(385, 335);
    const statusClip = { x: 14, y: 665, width: 335, height: 48 };
    const quiet = await capture(page, statusClip);
    await activate("Group selected objects"); // First and last have a middle neighbor.
    await expectFrame(page, statusClip, frame => !frame.data.equals(quiet.data),
      "the nonconsecutive selection was not rejected visibly");
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    await page.keyboard.press("Escape");
    await control("Cancel grouping").waitFor({ state: "detached" });
    assert.deepEqual(await roots(), [{ object: 0 }, { object: 1 }, { object: 2 }]);

    await activate("Select objects to group");
    await page.mouse.click(535, 335);
    await activate("Group selected objects");
    await control("Undo group objects").waitFor({ state: "attached" });
    const grouped = [{ object: 0 }, { group: { members: [{ object: 1 }, { object: 2 }] } }];
    assert.deepEqual(await roots(), grouped);
    await activate("Undo group objects");
    assert.deepEqual(await roots(), [{ object: 0 }, { object: 1 }, { object: 2 }]);
    await activate("Redo group objects");
    assert.deepEqual(await roots(), grouped);
  } finally {
    await page.close();
  }
}

async function labelCompositionSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const canvas = page.locator("#sketch");
  const control = name => canvas.getByText(name, { exact: true });
  const command = process.platform === "darwin" ? "Meta" : "Control";
  const agent = page.locator("input:focus, textarea:focus");
  const draft = value => control("Edit Label text").and(page.locator(`[aria-description="${value}"]`));
  const apply = control("Apply label");
  // Use the browser's text-agent event path on both engines.
  const composition = (text, ending = false) => agent.evaluate((input, { text, ending }) => {
    input.value = text;
    input.setSelectionRange(text.length, text.length);
    if (ending) {
      input.dispatchEvent(new CompositionEvent("compositionend", { data: text, bubbles: true }));
    } else {
      input.dispatchEvent(new InputEvent("input", {
        data: text, inputType: "insertCompositionText", isComposing: true, bubbles: true,
      }));
    }
  }, { text, ending });

  try {
    await canvas.focus();
    await page.keyboard.press("t");
    await page.keyboard.press("Enter");
    await agent.waitFor({ state: "attached" });
    await page.keyboard.insertText("Café");
    await draft("Café").waitFor({ state: "attached" });
    await page.keyboard.press(command + "+a");
    await composition("Cambio");
    await draft("Cambio").waitFor({ state: "attached" });
    await apply.and(page.locator(":disabled")).waitFor({ state: "attached" });
    await page.keyboard.press(command + "+Enter");
    await composition("", true);
    await draft("Café").waitFor({ state: "attached" });
    assert.equal(await control("Undo add label").count(), 0);

    await page.keyboard.press(command + "+a");
    await composition("Resumé");
    await draft("Resumé").waitFor({ state: "attached" });
    await composition("Résumé", true);
    await draft("Résumé").waitFor({ state: "attached" });
    await apply.and(page.locator(":enabled")).waitFor({ state: "attached" });
    assert.equal(await control("Undo add label").count(), 0);
    await page.keyboard.press(command + "+Enter");
    await control("Undo add label").waitFor({ state: "attached" });
    await control("Edit label").focus();
    await page.keyboard.press("Enter");
    await draft("Résumé").waitFor({ state: "attached" });
    await page.keyboard.press("Escape");
    await draft("Résumé").waitFor({ state: "detached" });
  } finally {
    await page.close();
  }
}

async function labelsSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const clip = { x: 398, y: 210, width: 244, height: 53 };
  const ime = await page.context().newCDPSession(page);
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const field = control("Edit Label text");
  const agent = page.locator("input:focus, textarea:focus");
  const fieldValue = async (text) => {
    await page.waitForFunction((value) => Array.from(document.querySelectorAll("#sketch button")).some(
      button => button.textContent === "Edit Label text" && (button.getAttribute("aria-description") ?? "") === value), text);
  };
  const command = process.platform === "darwin" ? "Meta" : "Control";
  try {
    const empty = await capture(page, clip);
    await page.mouse.move(430, 196);
    await page.mouse.down();
    await page.mouse.move(610, 286, { steps: 4 });
    await page.screenshot();
    await page.mouse.up();
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    const blank = await expectFrame(page, clip, frame => !frame.data.equals(empty.data),
      "the background card did not render");
    await activate("Text");
    assert.equal(await control("Text").getAttribute("aria-keyshortcuts"), "T");
    await page.mouse.click(520, 255);
    await agent.waitFor({ state: "attached" });
    assert.equal(await control("Math equation").count(), equations ? 1 : 0, "the test profile must match the browser build");
    await page.keyboard.insertText("Discard this draft");
    await activate("Cancel label");
    await field.waitFor({ state: "detached" });
    assert.equal(await control("Undo add label").count(), 0);

    await page.mouse.click(520, 255);
    await agent.waitFor({ state: "attached" });
    await page.keyboard.insertText("Caf");
    await ime.send("Input.imeSetComposition", { text: "é", selectionStart: 1, selectionEnd: 1 });
    await ime.send("Input.insertText", { text: "é" });
    await page.keyboard.press("Enter");
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.evaluate(() => navigator.clipboard.writeText("Step two"));
    await page.keyboard.press(command + "+v");
    await fieldValue("Café\nStep two");
    await control("Apply label").and(page.locator(":enabled")).waitFor({ state: "attached" });
    await activate("Apply label");
    await control("Undo add label").waitFor({ state: "attached" });
    const written = await expectFrame(page, clip, frame => !frame.data.equals(blank.data), "the label did not render");

    await activate("Edit label");
    await agent.waitFor({ state: "attached" });
    assert.equal(await field.getAttribute("aria-description"), "Café\nStep two");
    await page.keyboard.press(command + "+a");
    await page.keyboard.insertText("Measure");
    await fieldValue("Measure");
    await page.keyboard.press(command + "+Enter");
    await control("Undo edit label").waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => !frame.data.equals(written.data), "the label edit did not render");
    await activate("Undo edit label");
    await expectFrame(page, clip, frame => frame.data.equals(written.data), "undo did not restore the multiline label");

    await activate("Drawing files");
    const saved = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const project = await readFile(await (await saved).path());
    await control("Download drawing").waitFor({ state: "detached" });
    await activate("Drawing files");
    const chooser = page.waitForEvent("filechooser", { timeout: 5000 });
    await activate("Open drawing…");
    await (await chooser).setFiles({ name: "label.noon", mimeType: "application/json", buffer: project });
    await activate("Discard changes and open");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await control("Undo add label").waitFor({ state: "detached" });
    await page.mouse.click(520, 255);
    await control("Edit label").waitFor({ state: "attached" });
    await page.mouse.move(520, 255);
    await page.mouse.down();
    await page.mouse.move(592, 330, { steps: 4 });
    await page.screenshot();
    await page.mouse.up();
    await page.screenshot();
    assert.equal(await control("Undo move object").count(), 0,
      "dragging over the text moved the card underneath it");

    await page.mouse.dblclick(520, 255);
    await fieldValue("Café\nStep two");
    await activate("Cancel label");
    await field.waitFor({ state: "detached" });
    await activate("Text");
    await page.mouse.click(520, 255);
    await fieldValue("Café\nStep two");
    await activate("Cancel label");
    await activate("View");
    await activate("Source");
    const pending = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download .py");
    assert.match(await readFile(await (await pending).path(), "utf8"), /Text\("Café\\nStep two", font="Arimo"/);
  } finally {
    await page.close();
  }
}

async function freehandSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const clip = { x: 350, y: 252, width: 214, height: 110 };
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const beginStroke = async () => {
    await page.mouse.move(380, 340);
    await page.mouse.down();
    await page.mouse.move(456, 278, { steps: 5 });
  };
  try {
    const blank = await capture(page, clip);
    await page.locator("#sketch").focus();
    await page.keyboard.press("p");
    await control("Freehand").and(page.locator('[aria-pressed="true"][aria-keyshortcuts="P"]'))
      .waitFor({ state: "attached" });
    await beginStroke();
    await expectFrame(page, clip, frame => !frame.data.equals(blank.data), "the freehand preview did not paint");
    await page.keyboard.press("Escape");
    await page.mouse.up();
    await expectFrame(page, clip, frame => frame.data.equals(blank.data), "the cancelled stroke stayed visible");
    assert.equal(await control("Undo draw stroke").count(), 0);

    await beginStroke();
    await page.mouse.move(532, 330, { steps: 5 });
    await page.mouse.up();
    await control("Undo draw stroke").waitFor({ state: "attached" });
    await activate("Drawing files");
    const saved = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const project = await readFile(await (await saved).path());
    const [object] = JSON.parse(project).objects;
    assert.equal(object.content.shape, "path");
    assert.equal(object.style.fill, null);
    assert.equal(object.style.fill_opacity, 0);
    assert.match(JSON.stringify(object.content.path), /cubic_to/i);

    await activate("Drawing files");
    const chooser = page.waitForEvent("filechooser", { timeout: 5000 });
    await activate("Open drawing…");
    await (await chooser).setFiles({ name: "ink.noon", mimeType: "application/json", buffer: project });
    await activate("Discard changes and open");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await control("Undo draw stroke").waitFor({ state: "detached" });
    await page.mouse.click(456, 278);
    await control("Animate").waitFor({ state: "attached" });

    await activate("Edit path points");
    const finish = control("Finish editing path");
    const applyPoint = control("Apply point position");
    await finish.waitFor({ state: "attached" });
    await page.locator("#sketch:focus").waitFor({ state: "attached" });
    await page.keyboard.press("BracketRight");
    await finish.and(page.locator('[aria-description^="Point 2 of "]')).waitFor({ state: "attached" });
    await page.keyboard.press("ArrowUp");
    await applyPoint.waitFor({ state: "attached" });
    assert.equal(await control("Undo edit path").count(), 0);
    await page.keyboard.press("Escape");
    await finish.waitFor({ state: "attached" });
    assert.equal(await control("Undo edit path").count(), 0);
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("ArrowUp");
    await applyPoint.waitFor({ state: "attached" });
    await page.keyboard.press("Enter");
    await control("Undo edit path").waitFor({ state: "attached" });
    await activate("Finish editing path");
    await finish.waitFor({ state: "detached" });
    await activate("Drawing files");
    const keyboardSave = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const [nudged] = JSON.parse(await readFile(await (await keyboardSave).path())).objects;
    assert.notDeepEqual(nudged.content.path.commands[1], object.content.path.commands[1]);
    nudged.content.path.commands[1] = object.content.path.commands[1];
    assert.deepEqual(nudged, object, "moving the second point changed another path command or property");
    await activate("Undo edit path");
    await control("Redo edit path").waitFor({ state: "attached" });
    await activate("Edit path points");
    await finish.waitFor({ state: "attached" });

    const dragStart = async () => {
      const target = { x: 394, y: 312, width: 6, height: 6 };
      const before = await capture(page, target);
      await page.mouse.move(380, 340);
      await page.mouse.down();
      await page.mouse.move(397, 315, { steps: 5 });
      await expectFrame(page, target, (frame) => !frame.data.equals(before.data), "the path anchor did not preview at its destination");
    };
    await dragStart();
    await page.keyboard.press("Escape");
    await page.mouse.up();
    assert.equal(await control("Undo edit path").count(), 0);

    await dragStart();
    await page.mouse.up();
    await control("Undo edit path").waitFor({ state: "attached" });
    await activate("Finish editing path");
    await activate("Drawing files");
    const edited = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const [revised] = JSON.parse(await readFile(await (await edited).path())).objects;
    assert.notDeepEqual(revised.content.path.commands[0], object.content.path.commands[0]);
    assert.deepEqual(revised.content.path.commands.slice(1), object.content.path.commands.slice(1));
    assert.deepEqual(revised.transform, object.transform);
    assert.deepEqual(revised.style, object.style);
    await control("Download drawing").waitFor({ state: "detached" });
    await activate("Undo edit path");
    await control("Redo edit path").focus();
    await page.keyboard.press("ArrowRight");
    await control("Undo move object").waitFor({ state: "attached" });
    await activate("View");
    await activate("Source");
    const python = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download .py");
    assert.match(await readFile(await (await python).path(), "utf8"), /fill=None, fill_opacity=0,/);
  } finally {
    await page.close();
  }
}

async function equationSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const clip = { x: 400, y: 226, width: 240, height: 68 };
  const status = { x: 8, y: 657, width: 380, height: 56 };
  const equationInk = Buffer.from([0x7d, 0x74, 0x97, 0xff]);
  // Sample the artboard under the draft popup and look for the equation glyphs.
  const committedEquation = frame => pixel(frame, 20, 58) === 0xfef7ffff && frame.data.includes(equationInk);
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    const button = control(name).and(page.locator(":enabled"));
    await button.waitFor({ state: "attached" });
    await button.focus();
    await page.keyboard.press("Enter");
  };
  const field = control("Edit Equation (Typst)");
  const equation = (value) => field.and(page.locator(`[aria-description="${value}"]`));
  const command = process.platform === "darwin" ? "Meta" : "Control";
  const enterFormula = async (source, replace = false) => {
    await page.locator("input:focus").waitFor({ state: "attached" });
    if (replace) await page.keyboard.press(command + "+a");
    await page.keyboard.insertText(source);
    await equation(source).waitFor({ state: "attached" });
  };
  try {
    await activate("Text");
    await page.mouse.click(520, 258);
    await activate("Math equation");
    await activate("Edit Equation (Typst)");
    await enterFormula("frac(x, 2) = 3");
    await activate("Apply equation");
    await control("Undo add label").waitFor({ state: "attached" });
    const initial = await expectFrame(page, clip, committedEquation, "the committed fraction did not render");

    await activate("Drawing files");
    const download = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const original = await readFile(await (await download).path());
    await control("Download drawing").waitFor({ state: "detached" });
    await activate("Drawing files");
    const picker = page.waitForEvent("filechooser", { timeout: 5000 });
    await activate("Open drawing…");
    await (await picker).setFiles({ name: "equation.noon", mimeType: "application/json", buffer: original });
    await activate("Discard changes and open");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await control("Undo add label").waitFor({ state: "detached" });
    await activate("View");
    await activate("Scene");
    await activate("Label 1");
    await activate("Edit equation");
    await equation("frac(x, 2) = 3").waitFor({ state: "attached" });
    await enterFormula("frac(", true);
    const beforeError = await capture(page, status);
    await activate("Apply equation");
    await expectFrame(page, status, frame => !frame.data.equals(beforeError.data), "the invalid equation did not show an error");
    await equation("frac(").waitFor({ state: "attached" });
    assert.equal(await control("Undo edit label").count(), 0, "the invalid equation was committed");

    await activate("Edit Equation (Typst)");
    await enterFormula("sqrt(x) = 4", true);
    await activate("Apply equation");
    await control("Undo edit label").waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => committedEquation(frame) && !frame.data.equals(initial.data),
      "the revised equation did not render");
    await activate("View");
    await activate("Source");
    const exported = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download .py");
    assert.match(await readFile(await (await exported).path(), "utf8"), /MathTypst\("sqrt\(x\) = 4", font_size=36/);
    await activate("Undo edit label");
    await control("Redo edit label").waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => frame.data.equals(initial.data), "undo did not restore the fraction");
  } finally {
    await page.close();
  }
}

async function keyboardPlacementSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const canvas = page.locator("#sketch");
  const control = (name) => canvas.getByText(name, { exact: true });
  const place = async (key, name) => {
    await page.keyboard.press(key);
    await control(name).and(page.locator('[aria-pressed="true"]')).waitFor({ state: "attached" });
    await page.keyboard.press("Enter");
  };
  const center = { x: 550, y: 360, width: 1, height: 1 };
  const command = process.platform === "darwin" ? "Meta" : "Control";
  try {
    const blank = await capture(page, center);
    await control("Circle").focus();
    await page.keyboard.press("Enter");
    await control("Circle").and(page.locator('[aria-pressed="true"]')).waitFor({ state: "attached" });
    assert.equal(await control("Undo draw circle").count(), 0,
      "Enter on the toolbar placed a circle instead of selecting the tool");

    for (const name of ["Rectangle", "Select"]) {
      await page.keyboard.press("Shift+Tab");
      assert.equal(await page.locator(":focus").textContent(), name);
    }
    await page.keyboard.press("Shift+Tab");
    assert.equal(await page.locator(":focus").getAttribute("id"), "sketch");
    await place("r", "Rectangle");
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    await expectFrame(page, center, frame => !frame.data.equals(blank.data),
      "keyboard placement did not paint a rectangle at the center of the view");
    await page.keyboard.press("ArrowRight");
    await control("Undo move object").waitFor({ state: "attached" });
    await place("c", "Circle");
    await control("Undo draw circle").waitFor({ state: "attached" });

    const field = control("Edit Label text");
    await place("t", "Text");
    await field.waitFor({ state: "attached" });
    await page.keyboard.press("Escape");
    await field.waitFor({ state: "detached" });
    await page.keyboard.press("Enter");
    await page.locator("input:focus, textarea:focus").waitFor({ state: "attached" });
    await page.keyboard.type("center");
    await page.keyboard.press("Enter");
    await page.keyboard.type("label");
    await page.waitForFunction(() => [...document.querySelectorAll("#sketch button")].some(
      button => button.textContent === "Edit Label text"
        && button.getAttribute("aria-description") === "center\nlabel"));
    await page.keyboard.press(`${command}+Enter`);
    await control("Undo add label").waitFor({ state: "attached" });

    await canvas.focus();
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      page.keyboard.press(`${command}+s`),
    ]);
    const project = JSON.parse(await readFile(await file.path(), "utf8"));
    assert.deepEqual(project.objects.map(object => object.content.shape), ["rectangle", "circle", "text"]);
    assert.ok(Math.abs(project.objects[0].transform.translation.x - 0.1) < 1e-6);
    for (const object of project.objects.slice(1)) {
      assert.deepEqual(object.transform.translation, { x: 0, y: 0, z: 0 });
    }
    assert.equal(project.objects[2].content.source, "center\nlabel");
  } finally {
    await page.close();
  }
}

async function keyboardMoveSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const canvas = page.locator("#sketch");
  const control = (name) => canvas.getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).and(page.locator(":enabled")).focus();
    await page.keyboard.press("Enter");
  };
  const draft = control("Cancel Move destination");
  const focusDraft = async () => {
    await draft.waitFor({ state: "attached" });
    await canvas.and(page.locator(":focus")).waitFor({ state: "attached" });
  };
  const start = async () => {
    await activate("Animate");
    await activate("Move");
    await focusDraft();
  };
  const download = async () => {
    const command = process.platform === "darwin" ? "Meta" : "Control";
    await canvas.focus();
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      page.keyboard.press(`${command}+s`),
    ]);
    return JSON.parse(await readFile(await file.path(), "utf8"));
  };
  const clip = { x: 636, y: 360, width: 1, height: 1 };
  try {
    await canvas.focus();
    await page.keyboard.press("r");
    await page.keyboard.press("Enter");
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    const original = await download();
    const before = await capture(page, clip);
    await start();
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Escape");
    await draft.waitFor({ state: "detached" });
    assert.deepEqual(await download(), original);

    await start();
    for (let n = 0; n < 6; n++) await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Enter");
    await control("Undo add animation").waitFor({ state: "attached" });
    assert.equal(await control("Edit Move duration (s)").count(), 0);
    await activate("Preview drawing");
    await activate("Play preview");
    const slider = canvas.locator('[role="slider"][aria-label="Preview"]');
    await slider.and(page.locator('[aria-valuenow="1"]')).waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => !frame.data.equals(before.data),
      "the key-authored Move did not reach its destination");
    await activate("Preview start");
    await expectFrame(page, clip, frame => frame.data.equals(before.data),
      "rewinding did not restore the key-authored Move");
    await activate("Return to layout");
    await slider.waitFor({ state: "detached" });
    const moved = await download();
    assert.deepEqual(moved.objects, original.objects);
    assert.equal(moved.tracks.length, 1);
    assert.ok(Math.abs(moved.tracks[0].action.to[0] - 0.6) < 1e-6);

    await activate("Timeline");
    await activate("Change destination");
    await focusDraft();
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("Enter");
    await control("Undo edit animation").waitFor({ state: "attached" });
    const revised = await download();
    const expected = structuredClone(moved);
    expected.tracks[0].action.to[1] = 0.2;
    assert.deepEqual(revised, expected, "editing with the arrow keys changed a different authored value");
  } finally {
    await page.close();
  }
}

async function sceneKeyboardSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const canvas = page.locator("#sketch");
  const control = name => canvas.getByText(name, { exact: true });
  const activate = async name => {
    const button = control(name).and(page.locator(":enabled"));
    await button.waitFor({ state: "attached" });
    await button.focus();
    await page.keyboard.press("Enter");
  };
  const count = 1000;
  const card = index => `Card ${String(index + 1).padStart(4, "0")}`;
  const selected = index => control(card(index)).and(page.locator(':focus[aria-pressed="true"]'));
  const command = process.platform === "darwin" ? "Meta" : "Control";
  const save = async () => {
    await canvas.focus();
    const [download] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      page.keyboard.press(`${command}+s`),
    ]);
    return readFile(await download.path());
  };
  try {
    const example = JSON.parse(await readFile(new URL("fixtures/connected-cards.noon", import.meta.url)));
    const original = {
      version: example.version,
      objects: Array.from({ length: count }, (_, index) => {
        const object = structuredClone(example.objects[0]);
        object.name = card(index);
        object.content.size = { x: 0.24, y: 0.18 };
        object.transform.translation = { x: (index % 40 - 19.5) * 0.31, y: (12 - Math.floor(index / 40)) * 0.24, z: 0 };
        return object;
      }),
      roots: Array.from({ length: count }, (_, object) => ({ object })),
      tracks: [{ object: count - 1, timing: { start_time: 0, duration: 1, easing: "smooth" }, action: { kind: "reveal" } }],
    };
    const picker = page.waitForEvent("filechooser", { timeout: 5000 });
    await page.keyboard.press(`${command}+o`);
    await (await picker).setFiles({
      name: "scene-list.noon", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(original)),
    });
    for (const panel of ["Scene", "Source", "Timeline"]) {
      await activate("View");
      await activate(panel);
      await control(panel).waitFor({ state: "detached" });
    }
    await control("Copy Python").waitFor({ state: "attached" });
    const before = await save();
    assert.equal(JSON.parse(before).objects.length, count);
    await activate(card(0));
    await selected(0).waitFor({ state: "attached" });
    await page.keyboard.press("ArrowDown");
    await selected(1).waitFor({ state: "attached" });
    await page.keyboard.press("End");
    await selected(count - 1).waitFor({ state: "attached" });
    assert.equal(await control(card(0)).count(), 0);
    assert.ok(await canvas.getByText(/^Card \d{4}$/).count() <= 12, "too many offscreen Scene rows were exposed");
    await page.keyboard.press("ArrowLeft");
    assert.equal(await selected(count - 1).count(), 1);
    await page.keyboard.press("Home");
    await selected(0).waitFor({ state: "attached" });
    await page.keyboard.press("End");
    await selected(count - 1).waitFor({ state: "attached" });
    assert.ok((await save()).equals(before), "scene navigation changed the drawing");
    assert.equal(await control("Undo move object").count(), 0);

    const duration = control("Edit Reveal duration (s)");
    await activate("Edit Reveal duration (s)");
    await page.locator("input:focus").waitFor({ state: "attached" });
    await page.keyboard.press(command + "+a");
    await page.keyboard.insertText("2");
    await duration.and(page.locator('[aria-description="2"]')).waitFor({ state: "attached" });
    await page.keyboard.press("Enter");
    await control("Undo edit animation").waitFor({ state: "attached" });
    await activate("Preview drawing");
    await activate("Preview end");
    await canvas.locator('[role="slider"][aria-label="Preview"][aria-valuenow="2"]').waitFor({ state: "attached" });
    await activate("Return to layout");
    await activate("Undo edit animation");
    await control("Redo edit animation").waitFor({ state: "attached" });
    await duration.and(page.locator('[aria-description="1"]')).waitFor({ state: "attached" });
    assert.ok((await save()).equals(before), "Undo after preview did not restore the large drawing");
  } finally {
    await page.close();
  }
}

async function timelineKeyboardSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const canvas = page.locator("#sketch");
  const control = name => canvas.getByText(name, { exact: true });
  const activate = async name => {
    await control(name).and(page.locator(":enabled")).focus();
    await page.keyboard.press("Enter");
  };
  const command = process.platform === "darwin" ? "Meta" : "Control";
  const download = async () => {
    await canvas.focus();
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      page.keyboard.press(`${command}+s`),
    ]);
    return JSON.parse(await readFile(await file.path(), "utf8"));
  };
  const focused = name => control(name).and(page.locator(":focus"));
  const active = name => focused(name).and(page.locator('[aria-pressed="true"]'));
  const reveal = "Reveal action, 0 to 1 seconds";
  const move = "Move action, 1 to 2 seconds";
  try {
    await canvas.focus();
    await page.keyboard.press("r");
    await page.keyboard.press("Enter");
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    await activate("Animate");
    await activate("Reveal");
    await control("Undo add animation").waitFor({ state: "attached" });
    await activate("Animate");
    await activate("Move");
    await control("Cancel Move destination").waitFor({ state: "attached" });
    await canvas.and(page.locator(":focus")).waitFor({ state: "attached" });
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Enter");
    await control("Cancel Move destination").waitFor({ state: "detached" });
    await activate("Timeline");
    await activate("Move action, 0 to 1 seconds");
    await activate("Edit Move start (s)");
    await page.locator("input:focus").waitFor({ state: "attached" });
    await page.keyboard.press("End");
    await page.keyboard.press("Backspace");
    await page.keyboard.insertText("1");
    await page.keyboard.press("Enter");
    await control(move).waitFor({ state: "attached" });
    const original = await download();

    await activate(reveal);
    await active(reveal).waitFor({ state: "attached" });
    await page.keyboard.press("ArrowDown");
    await active(move).waitFor({ state: "attached" });
    await page.keyboard.press("ArrowUp");
    await active(reveal).waitFor({ state: "attached" });
    await page.keyboard.press("End");
    await active(move).waitFor({ state: "attached" });
    await page.keyboard.press("Home");
    await active(reveal).waitFor({ state: "attached" });
    await page.keyboard.press("ArrowLeft");
    assert.equal(await active(reveal).count(), 1);
    await page.keyboard.press("End");
    await active(move).waitFor({ state: "attached" });
    await page.keyboard.press("Delete");
    await control(move).waitFor({ state: "detached" });
    await active(reveal).waitFor({ state: "attached" });
    await control("Undo remove animation").waitFor({ state: "attached" });
    const edited = await download();
    assert.deepEqual(edited, { ...original, tracks: original.tracks.filter(track => track.action.kind === "reveal") });

    await activate(reveal);
    await page.keyboard.press(`${command}+z`);
    await control(move).waitFor({ state: "attached" });
    await active(reveal).waitFor({ state: "attached" });
    assert.deepEqual(await download(), original);
    await activate("Edit Reveal duration (s)");
    await page.locator("input:focus").waitFor({ state: "attached" });
    await page.keyboard.press("End");
    await page.keyboard.insertText("2");
    const duration = control("Edit Reveal duration (s)");
    await duration.and(page.locator('[aria-description="12"]')).waitFor({ state: "attached" });
    await page.keyboard.press("Backspace");
    await duration.and(page.locator('[aria-description="1"]')).waitFor({ state: "attached" });
    await page.keyboard.press("Enter");

    await activate(reveal);
    await active(reveal).waitFor({ state: "attached" });
    await page.keyboard.press("Backspace");
    await active(move).waitFor({ state: "attached" });
    await page.keyboard.press("Delete");
    await control(move).waitFor({ state: "detached" });
    await canvas.and(page.locator(":focus")).waitFor({ state: "attached" });
    const withoutActions = { ...original };
    delete withoutActions.tracks;
    assert.deepEqual(await download(), withoutActions);
  } finally {
    await page.close();
  }
}

async function shapePaletteSmoke() {
  const page = await openSketch({ width: 320, height: 750 }, { colorScheme: "dark" });
  const canvas = page.locator("#sketch");
  const control = name => canvas.getByText(name, { exact: true });
  const activate = async name => {
    await control(name).and(page.locator(":enabled")).focus();
    await page.keyboard.press("Enter");
  };
  try {
    const shapes = ["Line", "Ellipse", "Triangle", "Diamond"];
    for (const shape of shapes.slice(1)) {
      await activate("More shapes");
      assert.equal(await control("Line").getAttribute("aria-keyshortcuts"), "L");
      for (const entry of shapes) {
        await page.keyboard.press("Tab");
        assert.equal(await page.locator(":focus").textContent(), entry);
        if (entry === shape) break;
      }
      await page.keyboard.press("Enter");
      await control(shape).waitFor({ state: "detached" });
      await canvas.and(page.locator(":focus")).waitFor({ state: "attached" });
      await page.keyboard.press("Enter");
      await control(`Undo draw ${shape.toLowerCase()}`).waitFor({ state: "attached" });
    }
    await page.keyboard.press("l");
    await page.keyboard.press("Enter");
    await control("Undo draw line").waitFor({ state: "attached" });

    const command = process.platform === "darwin" ? "Meta" : "Control";
    await canvas.focus();
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      page.keyboard.press(`${command}+s`),
    ]);
    const { objects } = JSON.parse(await readFile(await file.path(), "utf8"));
    assert.deepEqual(objects.map(({ content }) => content.shape), ["circle", "path", "path", "line"]);
    assert.deepEqual(objects.slice(0, 3).map(({ name }) => name), ["Ellipse", "Triangle", "Diamond"]);
    assert.equal(objects[0].transform.scale.x, 1);
    assert.ok(Math.abs(objects[0].transform.scale.y - 0.6) < 1e-6);
    assert.deepEqual(objects[3].content.start, { x: -1, y: 0 });
    assert.deepEqual(objects[3].content.end, { x: 1, y: 0 });
  } finally {
    await page.close();
  }
}

async function signalHandoffSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const clip = { x: 125, y: 245, width: 850, height: 315 };
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).and(page.locator(":enabled")).focus({ timeout: 5000 });
    await page.keyboard.press("Enter");
  };
  const open = async () => {
    await activate("Drawing files");
    await control("Signal handoff").waitFor({ state: "attached" });
    assert.equal(await control("Rise over run").count(), equations ? 1 : 0);
    await activate("Signal handoff");
  };
  const framePixels = async () => {
    await activate("Drawing files");
    await control("Download frame PNG").and(page.locator(":enabled")).waitFor({ state: "attached" });
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      activate("Download frame PNG"),
    ]);
    return PNG.sync.read(await readFile(await file.path())).data;
  };
  const at = (frame, x, y) => pixel(frame, x - clip.x, y - clip.y);
  const shaftNear = (frame, y) => [-3, -2, -1, 0, 1, 2, 3].some(offset => {
    const color = at(frame, 554, y + offset);
    return (color >>> 24) > 176 && (color >>> 16 & 255) > 176;
  });
  const startFrame = (frame) =>
    at(frame, 930, 425) === 0x3d3656ff && at(frame, 205, 394) === 0x28454bff
    && shaftNear(frame, 371);
  const endFrame = (frame) =>
    at(frame, 930, 425) === 0x192632ff && at(frame, 205, 394) === 0x83dbc9ff
    && shaftNear(frame, 347) && !shaftNear(frame, 371);
  const time = (value) => control("Preview").and(page.locator(`[role="slider"][aria-valuenow="${value}"]`));

  try {
    await page.mouse.move(200, 280);
    await page.mouse.down();
    await page.mouse.move(300, 350, { steps: 4 });
    await page.screenshot();
    await page.mouse.up();
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    await open();
    await activate("Keep editing");
    await control("Keep editing").waitFor({ state: "detached" });
    await control("Undo draw rectangle").waitFor({ state: "attached" });
    await open();
    await activate("Discard changes and open");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await control("Undo draw rectangle").waitFor({ state: "detached" });

    await activate("Preview drawing");
    await time(0).waitFor({ state: "attached" });
    const first = await expectFrame(page, clip, startFrame, "the preview did not start with a level arrow and hidden waveform");
    await activate("Play preview");
    await time(3.05).waitFor({ state: "attached", timeout: 10000 });
    await control("Play preview").waitFor({ state: "attached" });
    await expectFrame(page, clip, endFrame, "the arrow did not lift with the output card");
    const last = await framePixels();
    await activate("Preview start");
    await time(0).waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => frame.data.equals(first.data), "the connected drawing did not rewind");
    await activate("Preview end");
    await time(3.05).waitFor({ state: "attached" });
    assert.ok((await framePixels()).equals(last), "direct seek differed from forward playback in the PNG");
    await activate("Return to layout");
    await control("Preview").and(page.locator('[role="slider"]')).waitFor({ state: "detached" });
    await expectFrame(page, clip, frame =>
      at(frame, 930, 425) === 0x3d3656ff && shaftNear(frame, 371),
    "Layout did not restore the authored position of the output card");

    const command = process.platform === "darwin" ? "Meta" : "Control";
    await page.locator("#sketch").focus();
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      page.keyboard.press(`${command}+s`),
    ]);
    assert.equal(file.suggestedFilename(), "signal-handoff.noon");
    const original = JSON.parse(await readFile(new URL("../examples/signal-handoff.noon", import.meta.url)));
    assert.deepEqual(JSON.parse(await readFile(await file.path(), "utf8")), original);

    await activate("View");
    await activate("Source");
    const exported = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download .py");
    const python = await readFile(await (await exported).path(), "utf8");
    assert.match(python, /self\.connect\(object_2, object_3, .*kind="arrow"\)/);
    assert.match(python, /object_3\.animate\.shift\(/);
  } finally {
    await page.close();
  }
}

async function slopeLessonSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const plot = { x: 155, y: 185, width: 180, height: 305 };
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    const button = control(name).and(page.locator(":enabled"));
    await button.focus({ timeout: 5000 });
    await page.keyboard.press("Enter");
  };
  const dotAt = (frame, x, y) => {
    const color = pixel(frame, x, y);
    const red = color >>> 24;
    const green = (color >>> 16) & 255;
    const blue = (color >>> 8) & 255;
    return red > green + 20 && blue > red - 20 && blue < 140;
  };
  const runIsVisible = (frame) => {
    const color = pixel(frame, 84, 286);
    return (color >>> 8 & 255) > (color >>> 24) + 45;
  };
  const playhead = control("Preview").and(page.locator('[role="slider"]'));
  const atTime = (time) => playhead.and(page.locator(`[aria-valuenow="${time}"]`));
  const atEnd = (frame) => dotAt(frame, 148, 19) && runIsVisible(frame);

  try {
    await activate("Drawing files");
    await activate("Rise over run");
    await expectFrame(page, plot, runIsVisible, "the slope lesson did not open");
    await activate("Preview drawing");
    await atTime(0).waitFor({ state: "attached" });
    const first = await expectFrame(page, plot, frame => dotAt(frame, 18, 286) && !runIsVisible(frame),
      "the point or its reveal was already at the final position");
    await activate("Preview end");
    await atTime(4.4).waitFor({ state: "attached" });
    await expectFrame(page, plot, atEnd, "the point did not reach (2, 5) with the run visible");
    await activate("Preview start");
    await expectFrame(page, plot, frame => frame.data.equals(first.data), "rewinding did not restore the first lesson frame");
    await activate("Play preview");
    await atTime(4.4).waitFor({ state: "attached", timeout: 10000 });
    await expectFrame(page, plot, atEnd, "playback did not arrive at the same endpoint as the seek");

    await activate("Return to layout");
    await playhead.waitFor({ state: "detached" });
    await page.mouse.click(166, 468);
    await activate("Timeline");
    await activate("Edit Move duration (s)");
    await page.locator("input:focus").waitFor({ state: "attached" });
    const command = process.platform === "darwin" ? "Meta" : "Control";
    await page.keyboard.press(`${command}+a`);
    await page.keyboard.insertText("1.4");
    await page.keyboard.press("Enter");
    await control("Undo edit animation").waitFor({ state: "attached" });

    await page.mouse.click(725, 431);
    await activate("Edit equation");
    await activate("Edit Equation (Typst)");
    await page.locator("input:focus").waitFor({ state: "attached" });
    const formula = "m = frac(5 - 1, 2 - 0) = 2";
    await page.keyboard.press(`${command}+a`);
    await page.keyboard.insertText(formula);
    await control("Edit Equation (Typst)").and(page.locator(`[aria-description="${formula}"]`))
      .waitFor({ state: "attached" });
    await activate("Apply equation");
    await control("Undo edit label").waitFor({ state: "attached" });

    await activate("Drawing files");
    const saved = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const project = JSON.parse(await readFile(await (await saved).path(), "utf8"));
    const expected = JSON.parse(await readFile(new URL("../examples/rise-over-run.noon", import.meta.url)));
    expected.tracks[0].timing.duration = 1.4;
    expected.objects.find(object => object.name === "Slope calculation").content.source = formula;
    assert.deepEqual(project, expected, "revising the lesson changed another authored value");

    await activate("View");
    await activate("Source");
    const exported = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download .py");
    const source = await readFile(await (await exported).path(), "utf8");
    assert.match(source, /MathTypst\("y = 2x \+ 1",/);
    assert.ok(source.includes(`MathTypst(${JSON.stringify(formula)},`));
    assert.match(source, /animate\.shift\(.*run_time=1\.4/);
  } finally {
    await page.close();
  }
}

async function drawConnectorSmoke() {
  const page = await openSketch({ width: 1100, height: 720 });
  const canvas = page.locator("#sketch");
  const clip = { x: 500, y: 315, width: 100, height: 120 };
  const control = (name) => canvas.getByText(name, { exact: true });
  const activate = async (name) => {
    await control(name).focus();
    await page.keyboard.press("Enter");
  };
  const drag = async (x, y, toX, toY) => {
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(toX, toY, { steps: 5 });
    await page.screenshot();
    await page.mouse.up();
  };
  const added = control("Undo add attached arrow");
  try {
    await drag(345, 306, 470, 414);
    await activate("Rectangle");
    await drag(645, 306, 770, 414);
    const empty = await capture(page, clip);
    await activate("More shapes");
    assert.equal(await control("Attached arrow").getAttribute("aria-keyshortcuts"), "A");
    await activate("Attached arrow");
    await control("Attached arrow").waitFor({ state: "detached" });
    await page.locator("#sketch:focus").waitFor({ state: "attached" });

    await page.mouse.move(455, 360);
    await page.mouse.down();
    await page.mouse.move(657, 360, { steps: 5 });
    await expectFrame(page, clip, frame => !frame.data.equals(empty.data), "the arrow draft did not appear");
    await page.keyboard.press("Escape");
    await expectFrame(page, clip, frame => frame.data.equals(empty.data), "Escape left the arrow draft on the canvas");
    await page.mouse.up();
    assert.equal(await added.count(), 0);

    const releaseWithoutMove = async (x) => {
      await canvas.evaluate((element, x) => {
        for (const [type, clientX, buttons] of [["pointerdown", 455, 1], ["pointerup", x, 0]]) {
          element.dispatchEvent(new PointerEvent(type, {
            bubbles: true, cancelable: true, clientX, clientY: 360,
            button: 0, buttons, pointerId: 1, pointerType: "mouse", isPrimary: true,
          }));
        }
      }, x);
    };
    await canvas.focus();
    await releaseWithoutMove(457);
    assert.equal(await added.count(), 0, "a click-sized release created an arrow");
    await releaseWithoutMove(657);
    await added.waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => !frame.data.equals(empty.data), "the attached arrow did not render");
    await page.mouse.click(550, 360);
    await control("Edit connector anchors").waitFor({ state: "attached" });
    await activate("Undo add attached arrow");
    await control("Redo add attached arrow").waitFor({ state: "attached" });
    await expectFrame(page, clip, frame => frame.data.equals(empty.data), "Undo left the arrow on the canvas");

    const cursor = { x: 440, y: 345, width: 28, height: 30 };
    const unmarked = await capture(page, cursor);
    await canvas.focus();
    await page.keyboard.press("a");
    for (let index = 0; index < 12; index++) await page.keyboard.press("ArrowLeft");
    const hovering = await expectFrame(page, cursor, frame => !frame.data.equals(unmarked.data),
      "the keyboard cursor did not reach the first shape");
    await page.keyboard.press("Enter");
    await expectFrame(page, cursor, frame => !frame.data.equals(hovering.data),
      "the first keyboard anchor did not settle");
    for (let index = 0; index < 25; index++) await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Enter");
    await added.waitFor({ state: "attached" });

    await page.mouse.click(706, 360);
    await activate("Animate");
    await activate("Move");
    await page.mouse.click(706, 464);
    await control("Undo add animation").waitFor({ state: "attached" });
    await activate("Preview drawing");
    await activate("Preview start");
    const start = await expectFrame(page, clip, frame => !frame.data.equals(empty.data), "the preview lost the attached arrow");
    await activate("Preview end");
    await expectFrame(page, clip, frame => !frame.data.equals(start.data)
      && !frame.data.equals(empty.data), "the arrow did not follow the animated endpoint");
    await activate("Preview start");
    await expectFrame(page, clip, frame => frame.data.equals(start.data), "seeking backward changed the start arrow");
    await activate("Return to layout");
    await control("Preview drawing").waitFor({ state: "attached" });

    await activate("Drawing files");
    const download = page.waitForEvent("download", { timeout: 5000 });
    await activate("Download drawing");
    const bytes = await readFile(await (await download).path());
    const project = JSON.parse(bytes);
    assert.equal(project.objects.length, 2);
    assert.equal(project.roots.length, 3);
    assert.deepEqual(project.roots[2].connection.endpoints, [0, 1]);
    assert.equal(project.roots[2].connection.reference_endpoints, true);
    await activate("Drawing files");
    const chooser = page.waitForEvent("filechooser", { timeout: 5000 });
    await activate("Open drawing…");
    await (await chooser).setFiles({ name: "attached-arrow.noon", mimeType: "application/json", buffer: bytes });
    await activate("Discard changes and open");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await expectFrame(page, clip, frame => frame.data.equals(start.data), "reopening moved or lost the attached arrow");
    assert.equal(await added.count(), 0);
  } finally {
    await page.close();
  }
}

async function connectorSmoke() {
  const page = await openSketch({ width: 1100, height: 720 }, { colorScheme: "dark" });
  const clip = { x: 510, y: 270, width: 80, height: 100 };
  const control = (name) => page.locator("#sketch").getByText(name, { exact: true });
  const activate = async (name) => {
    const button = control(name).and(page.locator(":enabled"));
    await button.waitFor({ state: "attached" });
    await button.focus();
    await page.keyboard.press("Enter");
  };
  const open = async (buffer) => {
    await activate("Drawing files");
    const picker = page.waitForEvent("filechooser", { timeout: 5000 });
    await activate("Open drawing…");
    await (await picker).setFiles({ name: "connected-cards.noon", mimeType: "application/json", buffer });
  };
  const download = async (name) => {
    await activate("Drawing files");
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 5000 }),
      activate(name),
    ]);
    await control(name).waitFor({ state: "detached" });
    return readFile(await file.path());
  };
  const arrowNear = (frame, y) => [-2, -1, 0, 1, 2].some(
    offset => pixel(frame, 40, y - clip.y + offset) > 0xf0f0f0ff,
  );
  const dragAnchor = async () => {
    const target = { x: 635, y: 323, width: 8, height: 8 };
    const before = await capture(page, target);
    await page.mouse.move(639, 360);
    await page.mouse.down();
    await page.mouse.move(639, 327, { steps: 5 });
    await expectFrame(page, target, (frame) => !frame.data.equals(before.data), "the connector anchor did not preview at its destination");
  };
  try {
    // Generated with noon::example_scenes::visual_authoring::preview and the shared file codec.
    const reference = await readFile(new URL("fixtures/connected-cards.noon", import.meta.url));
    await open(reference);
    await expectFrame(page, clip, frame => arrowNear(frame, 360), "the reference arrow did not render");
    const frameBefore = await download("Download frame PNG");
    await page.mouse.click(705, 391);
    await activate("Edit connector anchors");
    const finish = control("Finish editing connector");
    await finish.waitFor({ state: "attached" });
    await page.locator("#sketch:focus").waitFor({ state: "attached" });
    await page.keyboard.press("BracketLeft");
    await finish.and(page.locator('[aria-description="Anchor 2 of 2"]')).waitFor({ state: "attached" });
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("ArrowUp");
    await control("Apply point position").waitFor({ state: "attached" });
    assert.ok((await download("Download frame PNG")).equals(frameBefore), "PNG included the uncommitted anchor preview");
    await activate("Apply point position");
    await control("Undo edit connector").waitFor({ state: "attached" });
    await activate("Finish editing connector");
    await finish.waitFor({ state: "detached" });
    const keyboardDrawing = JSON.parse(await download("Download drawing"));
    const original = JSON.parse(reference);
    const [, keyAnchor] = keyboardDrawing.roots[0].connection.anchors;
    assert.equal(keyAnchor[0], -1.2);
    assert.ok(Math.abs(keyAnchor[1] - 0.2) < 1e-6, "the second connector anchor did not move up");
    keyboardDrawing.roots[0].connection.anchors[1] = original.roots[0].connection.anchors[1];
    assert.deepEqual(keyboardDrawing, original, "moving an anchor changed another authored value");
    const editedFrame = await download("Download frame PNG");
    assert.ok(!editedFrame.equals(frameBefore), "PNG missed the committed anchor move");
    await activate("Preview drawing");
    await control("Preview drawing").waitFor({ state: "detached" });
    const previewAt = (time) => page.locator(`#sketch [role="slider"][aria-label="Preview"][aria-valuenow="${time}"]`);
    await previewAt(0).waitFor({ state: "attached" });
    const previewStart = await download("Download frame PNG");
    await activate("Preview end");
    await previewAt(2).waitFor({ state: "attached" });
    assert.ok(!(await download("Download frame PNG")).equals(previewStart), "the PNG missed the new preview time");
    await activate("Preview start");
    await previewAt(0).waitFor({ state: "attached" });
    assert.ok((await download("Download frame PNG")).equals(previewStart), "backward seeking did not restore the preview PNG");
    await activate("Return to layout");
    await activate("Undo edit connector");
    await control("Redo edit connector").waitFor({ state: "attached" });
    assert.ok((await download("Download frame PNG")).equals(frameBefore), "Undo did not restore the original PNG");
    await activate("Edit connector anchors");
    await finish.waitFor({ state: "attached" });

    await dragAnchor();
    await page.keyboard.press("Escape");
    await page.mouse.up();
    await expectFrame(page, clip, frame => arrowNear(frame, 360), "cancelling the anchor drag changed the arrow");
    assert.equal(await control("Undo edit connector").count(), 0);

    await dragAnchor();
    await page.mouse.up();
    await control("Undo edit connector").waitFor({ state: "attached" });
    await activate("Finish editing connector");
    await expectFrame(page, clip, frame => arrowNear(frame, 344), "the arrow did not follow the new anchor");
    await activate("Undo edit connector");
    await expectFrame(page, clip, frame => arrowNear(frame, 360), "undo did not restore the old anchor");
    await activate("Redo edit connector");
    await expectFrame(page, clip, frame => arrowNear(frame, 344), "redo did not restore the edited anchor");
    const revised = await download("Download drawing");
    const before = JSON.parse(reference);
    const after = JSON.parse(revised);
    const [start, end] = after.roots[0].connection.anchors;
    assert.deepEqual(start, before.roots[0].connection.anchors[0]);
    assert.equal(end[0], -1.2);
    assert.ok(end[1] > 0.4 && end[1] < 0.5);
    assert.deepEqual(after.objects, before.objects);
    assert.deepEqual(after.tracks, before.tracks);

    await open(revised);
    await activate("Discard changes and open");
    await control("Discard changes and open").waitFor({ state: "detached" });
    await control("Undo edit connector").waitFor({ state: "detached" });
    await activate("Preview drawing");
    await activate("Preview end");
    await expectFrame(page, clip, frame => arrowNear(frame, 288), "the edited arrow detached during preview");
    await activate("Preview start");
    await expectFrame(page, clip, frame => arrowNear(frame, 344), "backward seeking lost the edited anchor");
  } finally {
    await page.close();
  }
}

try {
  browser = useWebKit ? await webkit.launch() : await chromium.launch({
    args: [...browserArgs("webgpu"), "--force-device-scale-factor=2"],
  });
  if (!useWebKit) await touchSmoke();
  await panelSmoke();
  await graphicsRecoverySmoke();
  if (!useWebKit) await accessibilitySmoke();
  await recoverySmoke();
  await unreadableDrawingSmoke();
  if (!useWebKit) await recoverySmoke({ hasTouch: true });
  await motionSmoke();
  await circleSmoke();
  await duplicateSmoke();
  await groupingSmoke();
  await labelCompositionSmoke();
  if (!useWebKit) await labelsSmoke();
  await keyboardPlacementSmoke();
  await keyboardMoveSmoke();
  await sceneKeyboardSmoke();
  await timelineKeyboardSmoke();
  await shapePaletteSmoke();
  await signalHandoffSmoke();
  if (equations) {
    await equationSmoke();
    await slopeLessonSmoke();
  }
  await freehandSmoke();
  await connectorSmoke();
  await drawConnectorSmoke();
  assert.deepEqual(browserErrors, []);
  console.log(`Noon Sketch WebGPU checks passed in ${useWebKit ? "WebKit" : "Chromium"}.`);
} finally {
  await browser?.close();
  await server.close();
}
