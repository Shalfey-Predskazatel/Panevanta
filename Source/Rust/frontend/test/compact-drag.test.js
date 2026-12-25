import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { setImmediate as tick } from "node:timers/promises";

// Exercise the shipped handlers without mounting a WebView.
const source = readFileSync(new URL("../src/main.jsx", import.meta.url), "utf8");
const start = source.indexOf("function sendDrag(action)");
const stop = source.indexOf("const disabled =", start);
assert.ok(start >= 0 && stop > start);
const create = new Function("invoke", "setNotice", "drag", "dragQueue",
  source.slice(start, stop) + "return {beginDrag, moveDrag, endDrag, cancelDrag}");

function fixture() {
  const calls = [], errors = [], queue = { current: Promise.resolve() };
  const gate = Promise.withResolvers();
  const api = create((cmd, {action}) => {
    assert.equal(cmd, "drag_compact");
    calls.push(action);
    if (action === "move") return gate.promise;
  }, error => errors.push(error), {current:null}, queue);
  const event = {button:0, pointerId:1, screenX:0, screenY:0,
    currentTarget:{setPointerCapture(){}}, preventDefault(){}};
  api.beginDrag(event);
  return {api, event, calls, gate, queue, errors};
}

test("rapid moves retain one pending update and release exactly once", async () => {
  const {api,event,calls,gate,queue,errors} = fixture();
  for(let x=0;x<=100;x++) api.moveDrag({...event, screenX:x});
  await tick();
  assert.deepEqual(calls, ["begin","move"]);
  gate.resolve();
  await tick();
  api.endDrag({...event,type:"pointerup"});
  api.endDrag({...event,type:"lostpointercapture"});
  await queue.current;
  assert.deepEqual(calls, ["begin","move","move","finish"]);
  assert.deepEqual(errors, []);
});

for (const reason of ["hidden", "lost mouse release"]) {
  test(reason + " cancels once and permits immediate restart", async () => {
    const {api,event,calls,gate,queue,errors} = fixture();
    api.moveDrag({...event,screenX:20,pointerType:"mouse",buttons:1});
    await tick();
    if (reason === "hidden") api.cancelDrag();
    else api.moveDrag({...event,screenX:30,pointerType:"mouse",buttons:0});
    api.endDrag({...event,type:"lostpointercapture"});
    api.cancelDrag();
    api.beginDrag(event);
    api.endDrag({...event,type:"pointerup"});
    gate.resolve();
    await queue.current;
    assert.deepEqual(calls, ["begin","move","end","begin","finish"]);
    assert.deepEqual(errors, []);
  });
}

for (const type of ["pointercancel","lostpointercapture","pointerup"]) {
  test(type + " during slow IPC cannot move the next gesture", async () => {
    const {api,event,calls,gate,queue,errors} = fixture();
    api.endDrag({...event,pointerId:2,type});
    api.moveDrag({...event,screenY:1});
    api.moveDrag({...event,screenY:2});
    await tick();
    api.endDrag({...event,type});
    api.beginDrag(event);
    api.endDrag({...event,type:"pointerup"});
    gate.reject(new Error("delayed failure"));
    await queue.current;
    assert.deepEqual(calls, ["begin","move",type==="pointerup"?"finish":"end","begin","finish"]);
    assert.deepEqual(errors, ["Error: delayed failure"]);
  });
}
