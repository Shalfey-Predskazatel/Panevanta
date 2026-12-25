// RTX application marks. Render every size independently, down to the tray icon.
const fs=require('node:fs'),path=require('node:path'),z=require('node:zlib')
process.chdir(__dirname)
function u32(n){let b=Buffer.alloc(4);b.writeUInt32BE(n>>>0);return b}
function chunk(k,d){return Buffer.concat([u32(d.length),Buffer.from(k),d,u32(z.crc32(d,z.crc32(Buffer.from(k))))])}
function png(w,h,data){
 const scan=Buffer.alloc(h*(4*w+1))
 for(let y=0;y<h;y++)data.copy(scan,y*(4*w+1)+1,y*4*w,(y+1)*4*w)
 return Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'),chunk('IHDR',Buffer.concat([u32(w),u32(h),Buffer.from([8,6,0,0,0])])),chunk('IDAT',z.deflateSync(scan,{level:9})),chunk('IEND',Buffer.alloc(0))])
}
const {abs,max,min,hypot,exp}=Math
const clamp=f=>min(1,max(0,f))
function mix(a,b,t){t=clamp(t);return [a[0]+(b[0]-a[0])*t,a[1]+(b[1]-a[1])*t,a[2]+(b[2]-a[2])*t]}
function box(x,y,w,h,r){x=abs(x)-w+r;y=abs(y)-h+r;return hypot(max(0,x),max(0,y))+min(0,max(x,y))-r}
// Signed distance to the rounded equilateral play triangle.
function play(x,y,r){
 const k=1.73205080757
 x=abs(x)-r;y+=r/k
 if(x+k*y>0){let u=x;x=(u-k*y)/2;y=(-k*u-y)/2}
 x-=max(-2*r,min(x,0))
 return -hypot(x,y)*Math.sign(y)
}
function star(x,y,r){
 const a=abs(x),b=abs(y)
 if(a>r||b>r)return hypot(min(a,b),max(a,b)-r)-.6
 return (r-.6)-hypot(r-a,r-b)
}
const white=[255,255,255],pearl=[236,238,255]
function sample(x,y,n,player){
 const tiny=n<=24
 const d=box(x,y,31.1,31.1,15.6)
 if(d>0)return
 const height=(32+y)/64
 const tilt=(x*.43+y+46)/92
 const shine=exp(-((x+17)**2+(y+28)**2)/430)
 let c=mix([174,89,255],[60,13,140],tilt)
 c=mix(c,[254,123,222],.75*shine)
 c=mix(c,[243,64,178],.7*exp(-((x-29)**2+(y-31)**2)/290))
 const wave=y-12+.44*x+.016*x*x
 if(wave>0)c=mix(c,[54,2,147],.23*exp(-wave/15))
 c=mix(c,[224,163,255],.21*exp(-abs(wave)/3))
 if(!tiny){
   c=mix(c,white,.14*exp(-abs(y+21+.23*x+.004*x*x)/8))
   c=mix(c,white,.14*exp(-abs(d+1.7)/1.6))
   if(d> -1.45)c=mix(c,white,.15+.55*(1-height)**2)
   if(d> -.53)c=mix(c,[62,10,129],.52)
 }
 if(player){
   const r=tiny?14.3:13.9, b=tiny?3.55:4.45
   const tri=play(y,x-.1,r)-b
   const echo=play(y-1.7,x+6.25,13.35)-3.95
   c=mix(c,[39,3,94],.35*exp(-max(0,tri-y*.12)/2))
   if(echo<=0)c=mix(c,mix([255,194,240],[208,147,250],height),.84)
   if(echo<=0&&echo>-.85&&!tiny)c=mix(c,white,.54)
   if(tri<=0){
     c=mix(white,pearl,clamp((y+3)/23))
     if(tri>-.88&&!tiny)c=mix(c,white,.82)
   }
 }else{
   const thickness=tiny?2.48:1.92
   const frame=box(x,y+3.35,19.5,13.7,4.9)
   const gap=hypot(x-15.8,y+15.9)
   const spark=star(x-15.8,y+15.9,tiny?8.65:9.75)
   const stand=min(box(x,y-14.1,thickness,4.8,.7),box(x,y-18.45,10,thickness,thickness-.1))
   const glyph=min(max(abs(frame)-thickness,(tiny?10.1:11.25)-gap),stand,spark)
   if(frame<0)c=mix(c,[228,159,255],.12+.22*exp(-abs(wave)))
   c=mix(c,[39,3,94],.37*exp(-max(0,glyph)/1.6))
   if(glyph<=0)c=mix(white,[238,219,255],.64*clamp(y/22))
 }
 return c
}
function render(n,player){
 const pixels=Buffer.alloc(4*n*n),ss=n<=32?12:n<=96?6:4
 for(let y=0;y<n;y++)for(let x=0;x<n;x++){
   const sum=[0,0,0];let hits=0
   for(let j=0;j<ss;j++)for(let i=0;i<ss;i++){
    let c=sample((x+(i+.5)/ss)*64/n-32,(y+(j+.5)/ss)*64/n-32,n,player)
    if(!c)continue
    for(let k=0;k<3;k++)sum[k]+=c[k]
    hits++
   }
   const idx=4*(y*n+x)
   if(hits)for(let k=0;k<3;k++)pixels[idx+k]=Math.round(sum[k]/hits)
   pixels[idx+3]=Math.round(255*hits/ss**2)
 }
 return pixels
}
const sizes=[16,20,24,28,32,36,40,44,48,56,60,64,72,80,96,128,256]
function build(player){
 const dir=player?'player/icons':'icons'
 const header=Buffer.alloc(6+16*sizes.length)
 header[2]=1;header[4]=sizes.length
 let pos=header.length
 const raw={},images=sizes.map((n,i)=>{
   const p=raw[n]=render(n,player)
   const img=png(n,n,p),at=6+16*i
   header[at]=header[at+1]=n%256;header[at+4]=1;header[at+6]=32
   header.writeUInt32LE(img.length,at+8);header.writeUInt32LE(pos,at+12);pos+=img.length
   if(n===24||n===64)fs.writeFileSync(dir+'/mark'+n+'.rgba',p)
   if(n===64)fs.writeFileSync(dir+'/app.png',img)
   if(n===24)fs.writeFileSync(dir+'/tray.png',img)
   if(n===256){
     fs.writeFileSync(dir+'/brand.png',img)
     fs.writeFileSync(player?'player/ui/brand.png':'frontend/src/assets/panevanta.png',img)
   }
   return img
 })
 fs.writeFileSync(dir+'/icon.ico',Buffer.concat([header,...images]))
 return raw
}
function preview(file,marks){
 const w=780,h=338,out=Buffer.alloc(w*h*4)
 for(let y=0;y<h;y++)for(let x=0;x<w;x++){
   const c=y<h/2?[28,23,35]:[247,245,253]
   out.set([...c,255],4*(y*w+x))
 }
 for(let row=0;row<2;row++)for(let col=0;col<2;col++){
   let ox=col*w/2+25
   for(const n of [128,64,40,24,16]){
     const src=marks[col][n],oy=row*h/2+Math.floor((h/2-n)/2)
     for(let y=0;y<n;y++)for(let x=0;x<n;x++){
       const i=(y*n+x)*4,j=((y+oy)*w+ox+x)*4,a=src[i+3]/255
       for(let k=0;k<3;k++)out[j+k]=Math.round(out[j+k]*(1-a)+src[i+k]*a)
     }
     ox+=n+18
   }
 }
 fs.writeFileSync(file,png(w,h,out))
}
const marks=[build(false),build(true)]
if(process.argv.includes('--preview'))preview(process.argv[process.argv.indexOf('--preview')+1],marks)
