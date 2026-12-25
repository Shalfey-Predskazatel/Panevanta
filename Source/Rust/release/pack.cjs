// Node 24+. A standard ZIP and a single-file, independently installable EXE.
// Paths are allow-listed. No application profiles or user settings are copied.
'use strict'
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto')
const {compress,libraries,walk}=require('./blocks.cjs')
const [platform,base,build,destination,cache]=process.argv.slice(2)
if(!['player','screen'].includes(platform)||!cache)throw Error('pack.cjs player|screen baseline build output cache')
const player=platform==='player', app=player?'RTX Video Player':'RTX Screen Enhancer'
const version=require('../tauri.conf.json').version
const binary=player?'rtx-video-player.exe':'rtx-screen-enhancer.exe'
const slug=app.replaceAll(' ','-')+'-'+version
const setup=path.join(build,'setup-'+platform+'.exe')
const folder=app+'/'
const bundledNotices = [
  'LICENSE','class-variance-authority-LICENSE.txt','clsx-license.txt',
  'fontsource-variable-ibm-plex-sans-LICENSE.txt','lucide-react-LICENSE.txt',
  'NVIDIA-DLSS-SDK-LICENSE.txt','radix-ui-react-dialog-LICENSE.txt',
  'radix-ui-react-select-LICENSE.txt','radix-ui-react-slot-LICENSE.txt',
  'radix-ui-react-switch-LICENSE.txt','react-dom-LICENSE.txt','react-LICENSE.txt',
  'tailwind-merge-LICENSE.md.txt','tailwindcss-LICENSE.txt'
]
const files=[
  [app+'.exe',path.join(build,binary)],
  ['README.ru.txt',path.join(__dirname,platform+'-ru.txt')],
  ['README.txt',path.join(__dirname,platform+'-en.txt')],
  ...libraries(base,player),
  ...bundledNotices.map(name=>['Licenses/'+name,path.join(base,'Licenses',name)]),
  ['Licenses/THIRD-PARTY.md',path.join(__dirname,'../THIRD-PARTY.md')],
  ...walk(path.join(__dirname,'licenses/common'),'Licenses/'),
  ...(player?walk(path.join(__dirname,'licenses/player'),'Licenses/'):[])
]
const names=files.map(([k])=>k.toLowerCase())
if(names.length!==new Set(names).size)throw Error('Conflicting file names')
const sha=buf=>crypto.createHash('sha256').update(buf).digest()
function entry(item,offset,central){
  const name=Buffer.from(folder+item.name,'utf8'),n=central?46:30,buf=Buffer.alloc(n+name.length)
  buf.writeUInt32LE(central?0x02014b50:0x04034b50)
  if(central){buf.writeUInt16LE(20,4);buf.writeUInt32LE(offset,42)}
  const i=central?6:4
  buf.writeUInt16LE(20,i)
  buf.writeUInt16LE(0x800,i+2)
  buf.writeUInt16LE(8,i+4)
  const d=new Date()
  buf.writeUInt16LE(((d.getFullYear()-1980)<<9)|((d.getMonth()+1)<<5)|d.getDate(),i+8)
  buf.writeUInt32LE(item.crc,i+10)
  buf.writeUInt32LE(item.packed,i+14)
  buf.writeUInt32LE(item.size,i+18)
  buf.writeUInt16LE(name.length,i+22)
  name.copy(buf,n)
  return buf
}
function output(name){
  const file=path.join(destination,name)
  const temp=file+'.part'
  const fd=fs.openSync(temp,'w'),digest=crypto.createHash('sha256')
  let pos=0
  return {
    tell(){return pos},
    write(buf){
      let done=0
      while(done<buf.length){
        const n=fs.writeSync(fd,buf,done,buf.length-done)
        if(!n)throw Error('Short write')
        done+=n
      }
      pos+=buf.length
      digest.update(buf)
    },
    finish(){
      fs.fsyncSync(fd)
      fs.closeSync(fd)
      if(pos>=2**31)throw Error(name+' exceeds GitHub release limit')
      const sum=digest.digest('hex')
      fs.renameSync(temp,file)
      fs.writeFileSync(file+'.sha256',sum+'  '+name+'\n')
      console.log(sum,name,pos)
    }
  }
}
async function pack(){
  fs.mkdirSync(destination,{recursive:true})
  const compressed=await compress(files,cache)
  const zip=output(slug+'-Portable-win-x64.zip'),exe=output(slug+'-Setup-win-x64.exe')
  exe.write(fs.readFileSync(setup))
  const index={app,version,stub:exe.tell(),remove:false,files:[]}
  const directory=[]
  for(const {file,crc,...item} of compressed){
    directory.push(entry({...item,crc},zip.tell(),true))
    zip.write(entry({...item,crc},zip.tell(),false))
    index.files.push({...item,offset:exe.tell()})
    const start=exe.tell()
    for await(const data of fs.createReadStream(file,{highWaterMark:1<<20})){
      zip.write(data)
      exe.write(data)
    }
    if(exe.tell()-start!==item.packed)throw Error('Incomplete data for '+item.name)
  }
  const cd=Buffer.concat(directory),end=Buffer.alloc(22)
  end.writeUInt32LE(0x06054b50)
  end.writeUInt16LE(directory.length,8)
  end.writeUInt16LE(directory.length,10)
  end.writeUInt32LE(cd.length,12)
  end.writeUInt32LE(zip.tell(),16)
  zip.write(cd);zip.write(end)
  const metadata=Buffer.from(JSON.stringify(index))
  const tail=Buffer.alloc(12);tail.writeUInt32LE(metadata.length);tail.write('RTXPKG10',4)
  exe.write(metadata);exe.write(sha(metadata));exe.write(tail)
  zip.finish()
  exe.finish()
  fs.writeFileSync(path.join(cache,platform+'-manifest.json'),JSON.stringify(index,null,2))
}
pack().catch(e=>{console.error(e);process.exitCode=1})
