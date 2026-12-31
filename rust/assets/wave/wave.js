const fs=require('fs'),{execFileSync:run}=require('child_process'),N=512;
function convert(args,input){return run('convert',args,{input,maxBuffer:4e6})}
const raw=['-size','512x512','-depth','8'];
const base=convert([process.argv[2],'-resize','512x512','-depth','8','rgb:-']);
function mask(path,blur){return convert([...raw,'xc:black','-fill','white','-draw', "path '"+path+"'",'-blur','0x'+blur,'gray:-'])}
let body=mask('M48 512 Q50 493 59 478 C14 469 20 401 42 359 C55 332 94 286 91 269 L88 237 Q87 228 81 214 Q79 205 86 204 Q78 193 74 178 C59 165 59 143 72 129 C88 78 145 47 198 64 C245 78 259 130 306 190 C346 239 389 268 420 344 Q457 423 475 512 Z',1);
let eyes=mask('M164 115 C168 80 218 89 218 123 C218 161 159 154 164 115 Z M63 150 C65 114 103 115 100 155 C97 192 60 188 63 150 Z M114 202 Q127 186 186 179 Q138 193 114 202 Z',1);
let tail=mask('M283 337 H375 V367 L421 334 L433 347 L360 428 H283 Z',1);
let yellow=Buffer.from(base),dark=Buffer.from(base),clip=x=>Math.min(1,Math.max(0,x)),mix=(a,b,t)=>a+(b-a)*t;
yellow=convert(['yellow.png','-depth','8','rgb:-']);
const gray=(buf,...args)=>convert([...raw,'gray:-',...args,'gray:-'],buf);
const cover=gray(body,'-threshold','20%','-morphology','Dilate','Disk:4','-blur','0x0.8');
const feather=gray(cover,"-blur","0x13");
const letters=convert([...raw,'xc:black','-font','/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc','-pointsize','65','-fill','white','-annotate','-3x-3+110+333','如何摸鱼','gray:-']);
const face=mask('M163.8 115 C168 80 218 89 218 123 C218 161 159 154 163.8 115 Z M62.6 150 C65 114 103 115 100 155 C97 192 60 188 62.6 150 Z M114 202 Q126 186 186 178.5 Q152 189 114 202 Z',.55);
const erase=mask('M288 343 H360 V389 Q395 368 423 335 L431 353 Q368 450 287 421 Z',1);
const swirl=convert([...raw,"xc:black","-stroke","white","-strokewidth","9","-fill","none","-draw","path 'M431 333 C395 389 350 426 317 413 C277 397 302 340 338 353 C360 360 355 387 337 387 C321 387 322 370 333 371'","-blur","0x0.5","gray:-"]);
let pts=[];
for(let j=0;j<N*N;j++)if(erase[j]>80&&body[j]>238)pts.push(3*j);
let tmp=Float32Array.from(yellow);
for(let t=0;t<650;t++)for(const i of pts)for(let k=i;k<i+3;k++)tmp[k]=(tmp[k-3]+tmp[k+3]+tmp[k-1536]+tmp[k+1536])/4;
for(let j=0;j<N*N;j++){
 let i=j*3,x=j%512,y=j>>9,m=cover[j]/255;
 if(x>=316&&y<=192)continue; if(!m&&!feather[j])continue; if(base[i]<38&&base[i+1]<58&&x>22&&y>53)m=Math.max(m,clip(feather[j]/96));
 let z=((203+y%42)*512+386+x%35)*3;
 let gold=swirl[j]/255;
 for(let k=0;k<3;k++){
 let bg=base[z+k]+(215-y)*.019-4*clip((140-x)/66);
 if(x<83)bg=mix(base[(Math.min(x,66)+512*(257+y%22))*3+k],bg,clip((x-59)/24));
 bg=mix(bg,[241,169,54][k],gold);
 bg=mix(bg,[255,232,172][k],letters[j]/255);
 dark[i+k]=Math.round(mix(base[i+k],bg,m*(1-face[j]/255)));
 yellow[i+k]=Math.round(tmp[i+k]);
 }
}
for(let [n,data] of Object.entries({start:yellow,end:dark}))fs.writeFileSync(n+'.png',convert([...raw,'rgb:-','png:-'],data));
let green=Buffer.from(yellow);
for(let j=0;j<N*N;j++){
 const i=j*3,m=body[j]/255*(1-face[j]/255);
 let v=(yellow[i+1]-180)*.37;
 for(let k=0;k<3;k++)green[i+k]=Math.round(mix(yellow[i+k],Math.max(0,[46,92,79][k]+v),m));
}
fs.writeFileSync('green.png',convert([...raw,'rgb:-','png:-'],green));
const uri=n=>'data:image/png;base64,'+fs.readFileSync(n+'.png').toString('base64');
fs.writeFileSync('output/Chameleon.html',`<!doctype html><meta charset=utf-8><title>变色龙 · 如何摸鱼</title><style>
body{margin:0;background:#102426;display:grid;place-items:center;height:100dvh}
main{width:min(100vmin,512px);aspect-ratio:1;position:relative}
img{position:absolute;width:100%;inset:0}
img+img{mask-image:linear-gradient(to bottom right,black 40%,transparent 60%);mask-size:300% 300%;animation:fade 4.8s linear infinite}
img:last-child{animation-name:tint}
@keyframes tint{0%,9%{mask-position:0% 0%}44%,100%{mask-position:100% 100%}}
@keyframes fade{0%,44%{mask-position:0% 0%}81%,100%{mask-position:100% 100%}}
</style><main aria-label="奶蛙融入变色龙书封，露出如何摸鱼">${['end','green','start'].map(n=>'<img alt="" src="'+uri(n)+'">').join('')}</main>`);
if(!process.argv.includes('--frames'))process.exit();
const buf=Buffer.alloc(base.length),weight=new Float64Array(1024);
for(let t=0;t<144;t++){
 const p=t/144,first=p<.44,src=first?yellow:green,dst=first?green:dark;
 const u=clip(first?(p-.09)/.35:(p-.44)/.37);
 for(let s=0;s<1024;s++){let v=clip((s/1024+2*u-1.2)/.6);weight[s]=v*v*(3-2*v)}
 for(let j=0;j<N*N;j++){
 const i=j*3,w=weight[(j%512)+(j>>9)];
 for(let k=i;k<i+3;k++)buf[k]=Math.round(mix(src[k],dst[k],w));
 }
 let off=0;while(off<buf.length)off+=fs.writeSync(1,buf,off);
}
