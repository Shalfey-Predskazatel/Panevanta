(()=>{const wanted=__PICKS__,out={},menus={};
for(const d of document.querySelectorAll('[class^="top-left_"] [class^="dropdown_"]')){
 const active=d.querySelector('[class^="headText_"]')?.textContent.trim()||'';
 const items=[...d.querySelectorAll('[class^="menu_"] [class^="item_"]')].slice(0,800);
 const names=items.map(x=>x.textContent.trim().slice(0,100));
 const k=/сезон/i.test(active)?'season':/сери[яийю]/i.test(active)?'episode':'voice';
 if(active){out[k]={active,names};menus[k]=items}
}
for(const k of ['season','episode','voice']){
 let choice=wanted[k];
 if(k==='episode'&&wanted.season&&!choice&&out.episode){
  choice=out.episode.names.find(x=>/(?:^|\D)0*1(?:\D|$)/.test(x))||out.episode.names[0]
 }
 if(!choice)continue;
 if(!out[k])return {missing:k};
 if(out[k].active===choice && !(k==='episode'&&__FORCE__))continue;
 const item=menus[k][out[k].names.indexOf(choice)];
 if(!item)return {missing:k};
 item.click();return {changed:k}
}
return out})()
