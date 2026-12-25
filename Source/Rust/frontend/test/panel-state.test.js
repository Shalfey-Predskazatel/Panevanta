import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { buildSync } from "esbuild";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

const dir = fileURLToPath(new URL("../src/", import.meta.url));
const src = readFileSync(new URL("../src/main.jsx", import.meta.url), "utf8");
const body = src.slice(0, src.indexOf("const windowLabel ="))
  .replace(/import "[^"]+\.css";/g, "")
  .replace("useState(initialStatus)", "useState(window.fixtureStatus)");
const bundle = buildSync({
  stdin: { contents: body + "\nexport {CompactApp, TrayApp};", loader:"jsx", resolveDir:dir },
  bundle:true, write:false, packages:"external", format:"cjs", platform:"node",
  jsx:"automatic", loader:{".png":"dataurl"}, define:{__PANE_VERSION__:'"test"'}
});
const host = {matchMedia: () => ({matches:false})};
const mod = {exports:{}};
new Function("require", "module", "window", bundle.outputFiles[0].text)(
  createRequire(import.meta.url), mod, host
);
for (const [name, Panel] of Object.entries(mod.exports)) {
  test(name + " exposes the failure and restores the right action", () => {
    const render = status => {
      host.fixtureStatus = status;
      return renderToStaticMarkup(React.createElement(Panel));
    };
    const failed = render({phase:"error",message:"GPU unavailable 0x887A0002"});
    assert.match(failed,/role="alert"[^>]*>GPU unavailable 0x887A0002/);
    assert.match(failed,/Запуск/);
    const running = render({phase:"running"});
    assert.doesNotMatch(running,/role="alert"|0x887A0002/);
    assert.match(running,/Стоп/);
    assert.match(render({phase:"idle"}),/Запуск/);
  });
}
