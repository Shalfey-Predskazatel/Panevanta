const id=Deno.args[0];
if(!/^\d{1,12}$/.test(id)) Deno.exit(1);
const url=new URL("https://api.kinobox.tv/api/players");
url.searchParams.set("kinopoisk",id);
url.searchParams.set("ts",String(Math.floor(Math.random()*10000)));
const response=await fetch(url,{signal:AbortSignal.timeout(9000),redirect:"error",headers:{Accept:"application/json"}});
if(!response.ok)Deno.exit(1);
const chunks=[];
let size=0;
for await(const chunk of response.body){
 if((size+=chunk.length)>1048576)Deno.exit(1);
 chunks.push(chunk);
}
console.log(JSON.stringify(JSON.parse(await new Blob(chunks).text())));