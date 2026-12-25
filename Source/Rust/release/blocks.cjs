// Build each compressed block once. ZIP and setup share its data and hashes.
'use strict'
const fs = require('node:fs'), path = require('node:path'), crypto = require('node:crypto'), z=require('node:zlib')
const {pipeline}=require('node:stream/promises')
function walk(dir, prefix=''){
  return fs.readdirSync(dir,{withFileTypes:true}).sort((a,b)=>a.name.localeCompare(b.name,'en')).flatMap(d=>{
    const filename=path.join(dir,d.name), rel=prefix+d.name
    if(d.isSymbolicLink())throw Error('No links permitted: '+rel)
    return d.isDirectory()? walk(filename,rel+'/') : [[rel,filename]]
  })
}
function libraries(base,player){
  const p=fs.existsSync(path.join(base,'Program','Panevanta.Native.dll'))?path.join(base,'Program'):base
  const list=['msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll','Panevanta.Native.dll','Panevanta.NR.dll']
  if(player)list.push('Player/deno.exe','Player/libmpv-2.dll','Player/yt-dlp.exe')
  const deps=['DLSS-NR','FFmpeg','NVIDIA-VideoFX','WebView2']
  return [...list.map(k=>[k,path.join(p,k)]),...deps.flatMap(k=>walk(path.join(base,'Dependencies',k),'Dependencies/'+k+'/'))]
}
async function block(cache,[name,source]){
  if(!/^[^:]+$/.test(name)||name.includes('..')||path.isAbsolute(name))throw Error('Unsafe path '+name)
  const stat=fs.statSync(source)
  if(!stat.isFile()||stat.size>=2**32)throw Error('Expected file below 4GiB')
  const sha=crypto.createHash('sha256')
  let crc=0
  for await(const data of fs.createReadStream(source,{highWaterMark:1<<20})){
    sha.update(data)
    crc=z.crc32(data,crc)
  }
  const hash=sha.digest('hex')
  const file=path.join(cache,hash+'.deflate')
  if(!fs.existsSync(file)){
    const tmp=file+'.'+crypto.randomUUID()+'.part'
    await pipeline(fs.createReadStream(source,{highWaterMark:1<<20}),z.createDeflateRaw({level:8,memLevel:9,chunkSize:1<<18}),fs.createWriteStream(tmp))
    if(!fs.existsSync(file))fs.renameSync(tmp,file)
    else fs.unlinkSync(tmp)
  }
  return {name,size:stat.size,packed:fs.statSync(file).size,hash,crc,file}
}
async function compress(entries,cache){
  fs.mkdirSync(cache,{recursive:true})
  const pending=entries.map((e,i)=>[e,i]).sort((a,b)=>fs.statSync(b[0][1]).size-fs.statSync(a[0][1]).size)
  const out=new Array(entries.length)
  async function worker(){
    while(pending.length){
      const [entry,i]=pending.shift()
      out[i]=await block(cache,entry)
      if(out[i].size>1e8)console.log(out[i].name,Math.round(out[i].packed/1048576)+' MiB')
    }
  }
  await Promise.all([worker(),worker(),worker(),worker()])
  return out
}
module.exports={walk,libraries,compress}
if(require.main===module)compress(libraries(process.argv[2],true),process.argv[3]).then(files=>{
  for(const player of [false,true]){
    const sum=files.filter(f=>player||!f.name.startsWith('Player/')).reduce((n,f)=>n+f.packed,0)
    console.log(player?'Player':'Screen',sum,'bytes, available before 2GiB',2**31-sum)
  }
}).catch(e=>{console.error(e.message);process.exitCode=1})
