import { Clipboard, openUrl, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import { type WorkspaceView, type WorkspaceAction } from "kithscope/workspace";
import { Control, IconButton, PageHeader, font } from "../components/Controls";

type Forward = WorkspaceView["forwards"][number];
type Recent = WorkspaceView["recentForwards"][number];

const target = (f:{kind:string;name:string;remote:number}) => `${f.kind==="Pod"?f.name:`${f.kind} ${f.name}`} · ${f.remote}`;

/** The address of a forward: opens it in the browser; dim while it starts or after it stopped. */
function Address(props:{port:number|null|undefined;live:boolean;failed?:boolean}) {
  const label=()=>props.port?`localhost:${props.port}`:"localhost:…";
  return <Button accessibilityLabel={`Open ${label()} in the browser`} tooltip={props.port&&props.live?`Open http://${label()}`:label()}
    disabled={!props.live||!props.port} onPress={()=>{ if(props.port) openUrl(`http://localhost:${props.port}`); }}
    class="h-[26px] w-[180px] shrink-0 px-2 flex-row items-center gap-[7px] rounded-[7px] focus:outline-2 focus:outline-ring"
    classList={{"bg-success/12":props.live,"bg-muted-foreground/12":!props.live}}>
    <View class="size-[7px] rounded-full shrink-0" classList={{"bg-success":props.live,"bg-destructive":!!props.failed,"bg-muted-foreground":!props.live&&!props.failed}}/>
    <Text class={`${font.caption} font-mono truncate`} classList={{"text-success":props.live,"text-muted-foreground":!props.live}}>{label()}</Text>
  </Button>;
}

/** Port forwards: a page like Settings, for managing what runs. Forwards start
 *  from a resource's Ports (or its row menu), never here. */
export function ForwardsPage(props:{model:WorkspaceView;navigate:(action:WorkspaceAction,id?:number)=>void;close:()=>void}) {
  const running=()=>props.model.forwards.filter(f=>f.state==="live"||f.state==="starting");
  return <View class="absolute inset-0 bg-background">
    <PageHeader title="Forwards">
      <If when={running().length>1}><Control outlined compact label="Stop all" onPress={()=>props.navigate("forwardStopAll")}/></If>
      <IconButton label="Close forwards" tooltip="Close forwards (⌘W)" icon="x" regular onPress={props.close}/>
    </PageHeader>
    <Scroll class="flex-1 min-h-0"><View class="px-7 pb-7 gap-[10px] max-w-[920px]">
      <If when={!props.model.forwards.length}><Text class={`${font.body} text-muted-foreground py-2`}>No forwards running</Text></If>
      <Each of={props.model.forwards} key={f=>f.id}>{f=>{
        const failed=()=>f().state==="failed"||f().state==="replaced";
        return <View class="min-h-[56px] flex-row items-center gap-[14px] px-[10px] py-2 rounded-[11px] bg-raised border border-line"
          classList={{"border-l-[3px] border-l-destructive":failed()}}>
          <Address port={f().local} live={f().state==="live"} failed={failed()}/>
          <View class="flex-1 min-w-0 gap-[1px]">
            <Text class={`${font.bodyStrong} text-foreground truncate`}>{target(f())}</Text>
            <Text class={`${font.caption} text-muted-foreground truncate`}>{f().via?`via ${f().via}`:f().kind} · {f().cluster} / {f().namespace}</Text>
            <If when={f().message}><Text class={`${font.caption} truncate`} classList={{"text-destructive":failed(),"text-warning":!failed()}}>{f().message}</Text></If>
          </View>
          <If when={!failed()}><Text class={`${font.caption} tabular-nums text-muted-foreground shrink-0`}>{f().state==="starting"?"Starting…":`${f().connections} connection${f().connections===1?"":"s"}`}</Text></If>
          <View class="flex-row items-center gap-1 shrink-0">
            <If when={failed()}><Control outlined compact label="Forward again" accessibilityLabel={`Forward ${target(f())} again`} onPress={()=>props.navigate("forwardRetry",f().id)}/></If>
            <If when={!failed()&&f().local}><IconButton label={`Copy localhost:${f().local}`} icon="copy" onPress={()=>{Clipboard.writeText(`http://localhost:${f().local}`);}}/></If>
            <IconButton label={failed()?`Remove ${target(f())}`:`Stop forwarding ${target(f())}`} icon="x" onPress={()=>props.navigate(failed()?"forwardForget":"forwardStop",f().id)}/>
          </View>
        </View>;
      }}</Each>
      <If when={props.model.recentForwards.length}>
        <Text class={`${font.label} text-muted-foreground pt-3 px-[2px]`}>Recent</Text>
        <Each of={props.model.recentForwards} key={r=>r.id}>{r=>
          <View class="min-h-[52px] flex-row items-center gap-[14px] px-[10px] py-2 rounded-[11px] border border-line">
            <Address port={(r() as Recent).local} live={false}/>
            <View class="flex-1 min-w-0 gap-[1px]">
              <Text class={`${font.body} text-foreground truncate`}>{target(r())}</Text>
              <Text class={`${font.caption} text-muted-foreground truncate`}>{r().kind} · {r().cluster} / {r().namespace}</Text>
              <If when={r().message}><Text class={`${font.caption} text-destructive truncate`}>{r().message}</Text></If>
            </View>
            <Control outlined compact label="Start" accessibilityLabel={`Start forwarding ${target(r())}`} disabled={!r().startable}
              tooltip={r().startable?undefined:`Connect ${r().cluster} to start`} onPress={()=>props.navigate("forwardRestart",r().id)}/>
            <IconButton label={`Remove ${target(r())}`} icon="x" onPress={()=>props.navigate("forwardForget",r().id)}/>
          </View>}</Each>
      </If>
    </View></Scroll>
  </View>;
}
