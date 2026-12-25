'use strict'
const $=id=>document.getElementById(id),doc=document.documentElement
const t=window.__TAURI__,w=t?.window.getCurrentWindow()
const invoke=(command,args)=>t.core.invoke(command,args)
const icons={
  sun:'<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4m11.2 11.2L19 19M5 19l1.4-1.4M17.6 6.4 19 5"/>',
  moon:'<path d="M20 14A9 9 0 0 1 10 4a9 9 0 1 0 10 10Z"/>',
  waves:'<path d="M2 6q2 2 5 0t5 0 5 0 5 0M2 12q2 2 5 0t5 0 5 0 5 0M2 18q2 2 5 0t5 0 5 0 5 0"/>',
  minus:'<path d="M5 12h14"/>',close:'<path d="m5 5 14 14M5 19 19 5"/>',
  check:'<path d="M4 12l5 5 11-11"/>',
  folder:'<path d="M3 19V6q0-2 2-2h5l2 3h6q2 0 2 2v1M3 19q0 1 2 1h13q2 0 2-2l2-7H7l-3 8"/>',
  screen:'<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M12 17v4m-5 0h10"/>',
  render:'<path d="M12 3 2 8l10 5 10-5Zm-10 9 10 5 10-5M2 16l10 5 10-5"/>',
  player:'<path d="M8 5v14l12-7Z"/><path d="M4 5v14"/>',
  audio:'<path d="M3 9v6m4-9v12m5-16v20m5-14v8m4-6v4"/>',
  launch:'<path d="M5 12h14m-7-7 7 7-7 7"/>',
  trash:'<path d="M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7"/>',
  mute:'<path d="M11 4 5 9H2v6h3l6 5ZM16 9l6 6m-6 0 6-6"/>',
  volume:'<path d="M11 4 5 9H2v6h3l6 5ZM15 9q3 3 0 6m3-9q6 6 0 12"/>'
}
const icon=key=>'<svg viewBox="0 0 24 24" aria-hidden="true">'+icons[key]+'</svg>'
const text=(id,label)=>{$(id).textContent=label}
const label=(id,v)=>{$(id).setAttribute('aria-label',v);$(id).title=v}
document.querySelectorAll('[data-icon]').forEach(el=>el.innerHTML=icon(el.dataset.icon))
let lang='ru',sound=false,mode='ready',data,last={count:0,component:'app'},issue='',warnings=[],confirming=false
const tr=(ru,en)=>lang==='ru'?ru:en
const gib=n=>(n/1073741824).toLocaleString(lang,{maximumFractionDigits:2,minimumFractionDigits:2})+tr(' ГБ',' GiB')
doc.dataset.motion=matchMedia('(prefers-reduced-motion: reduce)').matches?'off':'on'
function play(name){if(sound){const a=new Audio(name+'.wav');a.volume=.24;a.play().catch(()=>{})}}
function header(){
  const dark=doc.dataset.theme==='dark',fx=doc.dataset.motion==='on'
  text('locale',lang.toUpperCase())
  $('theme').innerHTML=icon(dark?'moon':'sun')
  $('sound').innerHTML=icon(sound?'volume':'mute')
  $('motion').setAttribute('aria-pressed',String(fx))
  $('sound').setAttribute('aria-pressed',String(sound))
  label('theme',tr(dark?'Включить светлую тему':'Включить тёмную тему',dark?'Switch to light mode':'Switch to dark mode'))
  label('motion',tr(fx?'Выключить анимации':'Включить анимации',fx?'Turn animations off':'Turn animations on'))
  label('sound',tr(sound?'Выключить звуки':'Включить звуки',sound?'Mute sounds':'Turn sounds on'))
  label('locale',tr('Switch to English','Переключить на русский'))
  label('browse',tr('Выбрать папку','Choose folder'))
  label('minimize',tr('Свернуть','Minimize'))
  label('close',tr('Закрыть','Close'))
}
function progress(v){
  last=v
  const p=Math.min(100,Math.floor(v.count*100/data.size))
  const names={rtx:'NVIDIA Video Effects',web:'WebView2',nr:'DLSS 5 NR',video:'FFmpeg',player:tr('Модули плеера','Player components'),app:data.app,commit:tr('Завершаем установку','Finishing installation'),done:tr('Готово','Done')}
  text('phase',names[v.component]||data.app)
  text('bytes',gib(v.count))
  text('total',gib(data.size))
  text('percent',p+'%')
  const meter=document.querySelector('.meter')
  meter.setAttribute('aria-valuenow',p)
  meter.firstElementChild.style.width=p+'%'
  if(mode==='busy'&&(v.component==='commit'||v.component==='done')){
    $('back').disabled=true;$('go').disabled=true;$('close').disabled=true
  }
}
function paint(){
  doc.lang=lang
  header()
  const p=data.player,remove=data.remove,busy=mode==='busy',done=mode==='done'
  document.body.classList.toggle('done',done)
  const intro=remove?tr('Удаление','Uninstall'):tr('Установка','Setup')
  text('product',data.app)
  text('brandline',intro+(p?tr(' · Видео · Звук',' · Video · Audio'):tr(' · Экран · Экспорт',' · Display · Export')))
  text('platform',tr('Windows 10 / 11  ·  x64','Windows 10 / 11  ·  x64'))
  text('headline',p?tr('Кино на вашем\nэкране','Movies on\nyour screen'):tr('Чётче каждый\nкадр','A clearer view\nof every frame'))
  text('intro',p?tr('Открывайте файлы и ссылки, выбирайте озвучку и субтитры. Эффекты RTX можно включать прямо во время просмотра.','Play local files and links, choose audio tracks and subtitles, and switch RTX effects on during playback.'):tr('Улучшайте изображение на экране в реальном времени или сохраняйте обработанные видео и фото в отдельные файлы.','Enhance your display in real time or export processed photos and videos as separate files.'))
  text('first',p?tr('Файлы и сетевые потоки','Local files and video streams'):tr('Обработка окна или всего экрана','Enhance one window or the full screen'))
  text('second',p?tr('Оригинал и режим с эффектами RTX','Original playback and RTX effects'):tr('Экспорт с очередью и паузой','Batch export with pause and resume'))
  $('firstIcon').innerHTML=icon(p?'player':'screen')
  $('secondIcon').innerHTML=icon(p?'audio':'render')
  text('space',remove?tr('Настройки останутся на компьютере','Your preferences will be kept'):tr('На диске потребуется ','Disk space needed ')+gib(data.size+67108864))
  text('version','v'+data.version)
  text('path-label',tr('Папка приложения','Application folder'))
  text('linkLabel',tr('Ярлык на рабочем столе','Create a desktop shortcut'))
  let step=tr('Папка установки','Destination'),heading=data.existing?tr('Обновить программу','Update the app'):tr('Готово к установке','Ready to install')
  let hint=tr('Все компоненты уже в комплекте. Для эффектов нужен совместимый драйвер NVIDIA RTX.','Everything is bundled. RTX effects require a supported NVIDIA graphics driver.')
  let action=data.existing?tr('Обновить','Update'):tr('Установить','Install'),glyph='check'
  let back=tr('Отмена','Cancel')
  if(remove){
    step=tr('На этом компьютере','On this computer')
    heading=tr('Удалить программу?','Uninstall this app?')
    hint=tr('Удалим файлы программы и её ярлыки. Ваши видео, экспорт и сохранённые настройки останутся на месте.','App files and shortcuts will be removed. Your videos, exports and preferences will be kept.')
    action=tr('Удалить','Uninstall');glyph='trash'
  }
  if(busy){
    step=intro;heading=remove?tr('Удаляем файлы','Removing files'):tr('Устанавливаем','Installing')
    hint=remove?tr('Проверяем, какие файлы принадлежат программе.','Checking which files belong to the app.'):tr('Распаковываем файлы и проверяем их целостность.','Extracting and verifying the application files.')
    action='';back=tr('Отменить','Cancel')
    if(confirming){heading=tr('Прервать установку?','Stop installing?');hint=tr('Временные файлы будут удалены.','Temporary files will be removed.');back=tr('Продолжить','Continue');action=tr('Прервать','Stop');glyph='close'}
    progress(last)
  }
  if(done){
    step=tr('Готово','Finished')
    heading=remove?tr('Программа удалена','App uninstalled'):tr('Можно запускать','Ready to launch')
    hint=remove?tr('Настройки сохранены для следующей установки.','Your preferences have been kept for a future installation.'):tr('Все файлы проверены. Откройте приложение сейчас или позже из меню «Пуск».','All files have been verified. Open the app now or later from the Start menu.')
    action=remove?tr('Закрыть','Close'):tr('Запустить','Launch');glyph=remove?'check':'launch';back=tr('Закрыть','Close')
  }
  if(issue&&!busy&&!done){
    heading=tr('Проверьте параметры','Check the details')
    hint=tr('Исправьте причину и повторите попытку.','Resolve the issue and try again.')
    action=tr('Повторить','Retry')
  }
  text('step',step);text('heading',heading);text('hint',hint)
  $('options').hidden=busy||done||remove
  $('warning').hidden=!issue&&!warnings.length
  text('warning',issue||warnings.join(' '))
  $('progress').hidden=!busy
  $('go').hidden=!action
  $('back').hidden=remove&&(busy||done)
  const locked=busy&&(remove||['commit','done'].includes(last.component))
  $('close').disabled=locked;$('back').disabled=locked;$('go').disabled=locked
  text('back',back)
  $('go').innerHTML=icon(glyph)+action
}
async function close(){
  if(mode==='busy'){
    if(!data.remove&&!$('close').disabled){confirming=!confirming;paint()}
    return
  }
  await w?.close()
}
async function submit(){
  if(!t)return
  if(mode==='busy'){
    if(confirming){confirming=false;paint();await invoke('cancel')}
    return
  }
  if(mode==='done'){
    try{if(!data.remove)await invoke('launch');await close()}
    catch(e){issue=String(e);paint()}
    return
  }
  if(!data.remove&&!$('path').value.trim()){$('path').focus();return}
  last={count:0,component:'app'}
  issue='';mode='busy';confirming=false;play('install');paint()
  try{
    warnings=await invoke('begin',{path:$('path').value,desktop:$('desktop').checked})
    mode='done';play('finish')
  }catch(e){
    mode='ready'
    if(String(e)!=='Установка отменена')issue=String(e)
    play('cancel')
  }finally{confirming=false;paint()}
}
$('theme').onclick=()=>{doc.dataset.theme=doc.dataset.theme==='dark'?'light':'dark';play('theme-'+doc.dataset.theme);header()}
$('locale').onclick=()=>{lang=lang==='ru'?'en':'ru';play('language');paint()}
$('sound').onclick=()=>{if(sound)play('sound-off');sound=!sound;if(sound)play('sound-on');header()}
$('motion').onclick=()=>{doc.dataset.motion=doc.dataset.motion==='on'?'off':'on';header()}
$('back').onclick=$('close').onclick=close
$('go').onclick=submit
$('minimize').onclick=()=>w?.minimize()
$('browse').onclick=async()=>{
  if(!t)return
  play('browse')
  try{const result=await invoke('choose');if(result){$('path').value=result;$('path').title=result;issue='';paint()}}
  catch(e){issue=String(e);paint()}
}
$('path').oninput=()=>{$('path').title=$('path').value}
document.addEventListener('keydown',e=>{if(e.key==='Escape')close();if(e.key==='Enter'&&document.activeElement===$('path'))submit()})
document.addEventListener('contextmenu',e=>e.preventDefault())
document.addEventListener('pointermove',e=>{
  const b=e.target.closest('button');if(!b||doc.dataset.motion==='off')return
  const r=b.getBoundingClientRect()
  b.style.setProperty('--mx',e.clientX-r.left+'px')
  b.style.setProperty('--my',e.clientY-r.top+'px')
},{passive:true})
async function start(){
  if(t){
    data=await invoke('details')
    await t.event.listen('setup-progress',ev=>progress(ev.payload))
  }else{
    const q=new URLSearchParams(location.search)
    const p=q.has('player'),app=p?'RTX Video Player':'RTX Screen Enhancer'
    data={app,player:p,remove:q.has('remove'),version:'0.10.0',path:'C:\\Apps\\'+app,size:p?3626319872:3375533000}
    doc.dataset.theme=q.has('light')?'light':'dark'
    lang=q.has('en')?'en':'ru'
  }
  document.querySelectorAll('.brand').forEach(img=>img.src=data.player?'player.png':'screen.png')
  $('path').value=data.path;$('path').title=data.path
  paint()
  await document.fonts.ready
  await w?.show()
}
start().catch(e=>{text('heading','RTX Setup');text('hint',String(e));w?.show()})