// Read publisher-declared media only. Never execute website scripts.
function source(html,page){
 const candidates=[]
 function add(raw, explicit=false){
   if(typeof raw!=='string'||!raw.trim()||raw.length>8192)return
   let u
   try{u=new URL(raw.replaceAll('&amp;','&').trim(),page)}catch{return}
   if(u.protocol!=='https:'||u.username||u.password||u.port||u.href===page)return
   if(explicit||/\.(m3u8|mp4|webm|mkv|mpd)$/i.test(u.pathname)) candidates.push(u.href)
 }
 function visit(obj,depth=0){
    if(depth>12||!obj||typeof obj!=='object')return
    if([obj['@type']].flat().includes('VideoObject'))add(obj.contentUrl,true)
    for(const child of Object.values(obj))visit(child,depth+1)
 }
 html=html.replace(/<!--[^]*?-->/g,'').replace(/<script\b([^>]*)>([^]*?)<\/script\s*>/gi,(_,attrs,body)=>{
    if(/type\s*=\s*["']application\/ld\+json["']/i.test(attrs))try{visit(JSON.parse(body))}catch{}
    return ''
 })
 for(const [tag] of html.matchAll(/<(?:video|source|meta|link)\b[^>]*>/gi)){
   const a=Object.fromEntries([...tag.matchAll(/([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi)].map(m=>[m[1].toLowerCase(),m[2]??m[3]??m[4]]))
   if(/^<video\b/i.test(tag))add(a.src,true)
   if(/^<source\b/i.test(tag))add(a.src,/^(video\/|application\/(?:vnd.apple.mpegurl|x-mpegurl|dash\+xml))/i.test(a.type||''))
   if(a.as==='video')add(a.href,true)
   if(a.itemprop==='contentUrl'||a.name==='twitter:player:stream')add(a.content||a.href,true)
   if(/^og:video(?::url|:secure_url)?$/.test(a.property))add(a.content)
 }
 return candidates.find(s=>/\.m3u8($|[?#])/i.test(s))||candidates[0]
}

const [page,ref]=Deno.args;
let response,current=new URL(page);
const signal=AbortSignal.timeout(7500);
for(let hops=0;hops<=3;hops++){
 try{
   response=await fetch(current,{redirect:'manual',credentials:'omit',signal,headers:{Referer:ref}});
 }catch{Deno.exit(signal.aborted?8:7)}
 if(![301,302,303,307,308].includes(response.status))break;
 const loc=response.headers.get('location');
 if(!loc||hops===3)Deno.exit(6);
 const dest=new URL(loc,current);
 if(dest.origin!==current.origin||dest.username||dest.password)Deno.exit(6);
 await response.body?.cancel();
 current=dest;
}
if(!response.ok){console.log(response.status);Deno.exit(2)}
const type=response.headers.get('content-type')||'';
if(/^(video\/|application\/(?:vnd.apple.mpegurl|x-mpegurl))/i.test(type)){
 console.log(current.href); Deno.exit(0);
}
if(!type.includes('text/html')) Deno.exit(3);
const data=[];let bytes=0;
for await(const part of response.body){
 if((bytes+=part.length)>2097152)Deno.exit(4);
 data.push(part);
}
const media=source(await new Blob(data).text(),current.href);if(media)console.log(media);else Deno.exit(5);