import { focusSourceRange } from "./playground-diagnostics.js";

export function sameInspectionFrame(a, b) {
  return !!a && !!b && a.session === b.session && a.sequence === b.sequence &&
    a.view_revision === b.view_revision && a.presentation === b.presentation;
}

export function inspectionSourceRange(source, line) {
  if (!Number.isSafeInteger(line) || line < 1) return null;
  const lines = source.split("\n");
  if (line > lines.length) return null;
  let from = 0;
  for (let i = 0; i < line - 1; i++) from += lines[i].length + 1;
  const text = lines[line - 1].replace(/\r$/, "");
  return { from, to: from + text.length };
}

export function installSceneInspection({ button, panel, target, editor, getContext, onPaused }) {
  const document = button.ownerDocument;
  const status = panel.querySelector("#scene-inspection-status");
  const path = panel.querySelector("#scene-inspection-path");
  const values = panel.querySelector("#scene-inspection-values");
  let context = null;
  let receipt = null;
  let ticket = 0;
  const clear = () => {
    receipt = null;
    path.replaceChildren();
    values.replaceChildren();
    path.hidden = values.hidden = true;
  };
  function close() {
    ticket++;
    context = null;
    panel.hidden = target.hidden = true;
    button.setAttribute("aria-expanded", "false");
    clear();
  }
  function show(data, time, run) {
    const tuple = list => list.slice(0, data.spatial ? 3 : 2)
      .map(value => Number(value.toFixed(3))).join(", ");
    const appendSourceLinks = (element, node) => {
      const lines = node.line === node.callerLine ? [node.line] : [node.line, node.callerLine];
      for (const [index, line] of lines.entries()) {
        if (!Number.isSafeInteger(line)) continue;
        const jump = document.createElement("button");
        jump.className = "secondary-button";
        jump.type = "button";
        jump.disabled = editor.value !== run.source;
        jump.textContent = `${index ? "Called from line" : "Line"} ${line}`;
        jump.addEventListener("click", () => {
          if (run.isCurrent() && editor.value === run.source &&
              sameInspectionFrame(receipt, run.player.inspectionPresentation)) {
            const range = inspectionSourceRange(run.source, line);
            if (range) focusSourceRange(editor, range);
          }
        });
        element.append(jump);
      }
    };
    const entry = (label, node) => {
      const li = document.createElement("li");
      li.textContent = label;
      appendSourceLinks(li, node);
      return li;
    };
    if (data.group) path.append(entry("Group", data.group));
    path.append(entry(data.kind, data.object));
    const coverage = data.textOcclusion;
    const subject = coverage?.rectangleSelected ? "This rectangle" : "A foreground rectangle";
    const label = coverage?.rectangleSelected ? "a label" : "this label";
    const readouts = [
      ["Position", tuple(data.position)],
      ["Bounds", data.bounds ? data.bounds.map(tuple).join(" to ") : "Unavailable"],
      ["Visibility", data.visible ? "Visible" : "Hidden"],
      ...(coverage ? [["Text coverage", coverage.fullyCovered
        ? `${subject} covers the visible bounds of ${label}.`
        : `${subject} may cover part of ${label}.`, coverage.other]] : []),
      ...(Number.isFinite(data.smallTextPx)
        ? [["Text size", `About ${data.smallTextPx.toFixed(1)} CSS px in this preview. May be hard to read.`]]
        : []),
      ...(data.textCrossesFrame ? [["Frame edge", "Text bounds extend past the displayed frame."]] : []),
      ...(data.overlappingText
        ? [["Text overlap", "Bounds overlap another label.", data.overlappingText]]
        : []),
      ["Opacity", Number(data.opacity.toFixed(3))],
      ["Stroke width", Number(data.strokeWidth.toFixed(3))],
      ["Reveal", Number(data.reveal.toFixed(3))],
      ["Timeline channels", data.timelineProperties.map(property =>
        typeof property === "string" ? property.replaceAll("_", " ") : "shader parameter").join(", ") || "None"],
      ["Effective driver", data.driven ? "Reported by runtime" : "None reported"],
    ];
    for (const [label, text, node] of readouts) {
      const name = document.createElement("dt");
      const value = document.createElement("dd");
      name.textContent = label;
      value.textContent = text;
      if (node) appendSourceLinks(value, node);
      values.append(name, value);
    }
    path.hidden = values.hidden = false;
    status.textContent = `Frame ${Number(time.toFixed(3))} s · ${data.spatial ? "World" : "Scene"} coordinates` +
      (editor.value === run.source ? "" : " · Source links available after Run");
  }

  editor.addEventListener("input", close);
  for (const node of [panel, target]) {
    node.addEventListener("keydown", event => {
      if (event.key === "Escape") {
        close();
        button.focus();
      }
    });
  }
  button.addEventListener("click", async () => {
    if (!panel.hidden) { close(); return; }
    const request = ++ticket;
    panel.hidden = false;
    button.setAttribute("aria-expanded", "true");
    status.textContent = "Pausing preview…";
    try {
      const run = getContext();
      const paused = await run.player.pause();
      if (request !== ticket || !run.isCurrent()) return;
      if (paused.playing !== false) throw new Error("The preview is still playing.");
      context = run;
      status.textContent = "Waiting for the paused picture…";
      onPaused(paused);
    } catch (error) {
      if (request === ticket) status.textContent = error.message;
    }
  });

  target.addEventListener("click", async (event) => {
    const run = context;
    if (!run?.isCurrent()) { close(); return; }
    const rect = run.canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const point = event.detail === 0 ? [0.5, 0.5] :
      [(event.clientX - rect.left) / rect.width, (event.clientY - rect.top) / rect.height];
    const displayed = run.player.inspectionPresentation;
    const request = ++ticket;
    clear();
    if (!displayed) {
      status.textContent = "Wait for the paused picture to display.";
      return;
    }
    status.textContent = "Inspecting…";
    try {
      const data = await run.player.inspectScenePoint({ receipt: displayed, point });
      if (request !== ticket || !run.isCurrent()) return;
      if (!sameInspectionFrame(displayed, run.player.inspectionPresentation)) {
        status.textContent = "The picture changed. Click the displayed object again.";
      } else if (!data) {
        status.textContent = "No inspectable object at this point.";
      } else {
        receipt = displayed;
        show(data.object, data.time, run);
      }
    } catch (error) {
      if (request === ticket) status.textContent = error.message;
    }
  });

  return {
    close,
    sync(state) {
      if (context === null) return;
      if (state?.playing || !context.isCurrent()) {
        close();
        return;
      }
      const current = context.player.inspectionPresentation;
      if (receipt && !sameInspectionFrame(receipt, current)) {
        clear();
        status.textContent = "Click an object in the paused picture.";
      }
      const displayed = state?.presentationReceipt;
      if (target.hidden && current && displayed?.session === current.session &&
          displayed.sequence === current.sequence && displayed.viewRevision === current.view_revision) {
        target.hidden = false;
        target.focus({ preventScroll: true });
        status.textContent = "Click an object in the paused picture.";
      }
    },
  };
}
