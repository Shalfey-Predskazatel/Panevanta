import {test} from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {runInNewContext} from "node:vm";

test("glass follows stationary mouse on scroll and clears on hide", () => {
  class Element {
    style = {setProperty() {}};
    closest(){return this;}
    matches(){return !!this.disabled;}
    getBoundingClientRect(){return {width:50,height:50,left:0,top:0};}
    isConnected = true;
    hasAttribute(){return this.lit;}
    setAttribute(){this.lit=true;}
    removeAttribute(){this.lit=false;}
  }
  const events={}, frames=[], first=new Element(), second=new Element();
  let hits=0;
  const host={addEventListener(key,fn){events[key]=fn;},removeEventListener(key){delete events[key];}};
  const document={...host,documentElement:host,elementFromPoint(){hits++;return second;}};
  const source=readFileSync(new URL("../src/lib/glass.js",import.meta.url),"utf8");
  let cleanup;
  runInNewContext(source.slice(source.indexOf("function useGlass"))+"\nuseGlass(true)",{
    Element,document,window:{...host,matchMedia:()=>({matches:true})},
    useEffect:fn=>{cleanup=fn();},requestAnimationFrame:fn=>frames.push(fn),cancelAnimationFrame(){}
  });
  events.pointermove({target:first,clientX:4,clientY:8});
  assert.equal(frames.length,0);
  assert.equal(first.lit,true);
  assert.equal(hits,0);
  for(let i=0;i<100;i++) events.scroll();
  assert.equal(frames.length,1);
  frames.shift()();
  assert.equal(hits,1);
  assert.equal(first.lit,false);
  assert.equal(second.lit,true);
  events.resize();
  events.visibilitychange();
  frames.shift()();
  assert.equal(second.lit,false);
  assert.equal(hits,1);
  cleanup();
  assert.deepEqual(Object.keys(events),[]);
});
