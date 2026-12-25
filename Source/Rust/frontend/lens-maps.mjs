// Static displacement maps shared across surfaces. No redraw loop or screen capture.
import {crc32,deflateSync} from "node:zlib";
import {mkdirSync,writeFileSync} from "node:fs";
const folder=new URL("./public/optics/",import.meta.url);
mkdirSync(folder,{recursive:true});
function u32(v){const b=Buffer.alloc(4);b.writeUInt32BE(v);return b}
function chunk(tag,bytes){
  const body=Buffer.concat([Buffer.from(tag),bytes]);
  return Buffer.concat([u32(bytes.length),body,u32(crc32(body))]);
}
function lens(name,w,h,r,lip){
  const stride=w*3+1,buf=Buffer.alloc(h*stride);
  for(let y=0;y<h;y++)for(let x=0;x<w;x++){
    const a=x+.5-w/2,b=y+.5-h/2;
    const dx=Math.abs(a)-w/2+r,dy=Math.abs(b)-h/2+r;
    const nx=Math.max(dx,0),ny=Math.max(dy,0),len=Math.hypot(nx,ny);
    const depth=r-len-Math.min(Math.max(dx,dy),0);
    const t=Math.min(1,Math.max(0,depth/lip));
    // Refract a perpendicular ray through a curved glass-to-air interface.
    const slope=Math.pow(1-t,1.75);
    const incidence=Math.asin(slope);
    const bend=Math.tan(incidence-Math.asin(slope/1.5))/Math.sqrt(1.25);
    // Rounded rectangle normal near the wall, gentle magnification through the centre.
    const sx=(len?nx/len:Number(dx>=dy))*Math.sign(a);
    const sy=(len?ny/len:Number(dy>dx))*Math.sign(b);
    const i=y*stride+1+x*3;
    buf[i]=Math.round(127.5-104*sx*bend-18*a*2/w);
    buf[i+1]=Math.round(127.5-104*sy*bend-18*b*2/h);
    buf[i+2]=128;
  }
  writeFileSync(new URL(name+".png",folder),Buffer.concat([
    Buffer.from("89504e470d0a1a0a","hex"),
    chunk("IHDR",Buffer.concat([u32(w),u32(h),Buffer.from([8,2,0,0,0])])),
    chunk("IDAT",deflateSync(buf)),chunk("IEND",Buffer.alloc(0))
  ]));
}
lens("panel",384,288,24,40);
lens("bar",640,64,22,24);
lens("key",192,44,13,17);
lens("round",64,64,25,20);
