// Ion background, adapted from David Haz's React Bits Lightfall.
// See React-Bits-LICENSE.txt. Use analytical halos instead of a bloom chain.
cbuffer Params:register(b0){float2 size;float travel;float bright;float4 covered;};
float4 vertex(uint id:SV_VertexID):SV_Position{
 return float4(id==2?3:-1,id==1?3:-1,0,1);
}
uint scramble(uint a){
 a^=a>>16;a*=0x7feb352du;a^=a>>15;a*=0x846ca68bu;return a^(a>>16);
}
float unit(uint x){return float(x&65535u)/65535;}
float3 tint(float x){
 if(x<.16)return float3(1,.035,.18);
 if(x<.30)return float3(.3,.13,1);
 if(x<.47)return float3(.025,.55,1);
 if(x<.68)return float3(.035,1,.49);
 if(x<.82)return float3(.88,.055,.56);
 return float3(.07,1,1);
}
float4 pixel(float4 sv:SV_Position):SV_Target{
 // Skip the projection and glow under the opaque dashboard panel.
 [branch] if(all(sv.xy>covered.xy)&&all(sv.xy<covered.zw))return float4(0,0,0,1);
 float2 uv=sv.xy/size;
 float2 p=(uv-.5)*float2(2,-2*size.y/size.x);
 float3 cam=float3(0,-.8888889,-.2222222),dir=float3(p,3);
 float3 d=(1-cam*sign(dir))/max(abs(dir),.000001);
 float u=min(d.x,min(d.y,d.z));
 [unroll] for(int n=0;n<5;n++){
  float3 h=cam+u*dir;float3 sq=h*h;
  u-=(dot(sq,sq)-1)/(4*dot(dir,sq*h));
 }
 float3 hit=cam+u*dir;float theta=atan2(hit.z,hit.y);
 float2 gx=float2(ddx(hit.x),ddy(hit.x));
 float2 gy=float2(ddx(theta),ddy(theta));
 float scale=max(length(gx),1e-8),det=max(abs(gx.x*gy.y-gx.y*gy.x),1e-12);
 float along=scale/det,skew=dot(gx,gy)/det;
 float spacing=.005/scale;
 float hw=min(1.18,max(.8,.00032/scale));
 float head=1.55;
 float3 light=0; float period=1.57079633;
 [unroll]for(uint layer=0;layer<1;layer++){
  float x=hit.x+layer*.000625;
  float col=floor(x/.005+.5);
  float across=(x-col*.005)/scale;
  uint seed=scramble(uint(int(col)+65536)+layer*0x9e3779b9u);
  if(unit(scramble(seed ^ 0x53b07f21u))>.62) continue;
  float hue=unit(seed>>16);
  float delta=theta-(9+travel)*(1+floor(unit(seed)*16)/16)-unit(scramble(seed))*period;
  delta-=period*floor(delta/period+.5);
  float ahead=delta*along-across*skew;
  float b=max(-delta,0), r=b*19;
  float fall=exp(-r)*(1-smoothstep(.5,.95,b/(.5*period)))*(1-smoothstep(1.2,3.2,r));
  float dist=across*across+max(0,ahead)*max(0,ahead);
  float rr=across*across+ahead*ahead;
  float w=.53*hw*lerp(.6,1,fall),s=max(w,.48);
  float trail=fall*w/s*exp(-.5*dist/(s*s));
  float a=max(.6*head,.7);
  float bulb=.6*head/a;
  float glint=bulb*bulb*exp(-.5*rr/(a*a))*3;
  float3 c=tint(hue);
  float halo=.009*fall*exp(-.075*dist)+.055*exp(-.07*rr);
  float weight=lerp(1.5,1+sin(9+travel+7*hue+4),.3);
  light+=((trail+halo)*c+glint*lerp(c,1,.6))*weight*(1-smoothstep(.37,.52,abs(across)/spacing));
 }
 light*=exp(-max(u*length(dir)-.6,0)*.8)*smoothstep(1.6,3.2,spacing);
 float3 color=sqrt(1-exp(-1.3*light*light/(light+.025)));
 float3 sky=float3(.028,.032,.055)+float3(.05,.072,.143)*exp(-7*uv.y*uv.y);
 sky+=float3(.096,.028,.123)*exp(-7*pow(abs(uv.x-.12),2)-8*uv.y);
 sky+=float3(.014,.085,.075)*exp(-9*pow(abs(uv.x-.96),2)-8*uv.y);
 float mask=1-.81*exp(-12*(uv.x-.5)*(uv.x-.5)-20*uv.y*uv.y);
 return float4(sky*.83+color*bright*(.57+.14*uv.y)*mask,1);
}
