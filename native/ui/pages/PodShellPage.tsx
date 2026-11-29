import { signal, Text, View, effect } from "nsh";
import { PodShellHost, PodShellTerminal, PodShellToolbar, WorkspaceIcon, type ShellView, type ShellCommand } from "kithscope/workspace";
import { Choice, Control, IconButton, font } from "../components/Controls";

/** One captured session: terminal text and input never cross the JS boundary. */
export function PodShellPage(props:{id:number;active:boolean;expanded:boolean;onClose:()=>void;onRunning?:(running:boolean)=>void}) {
  const model=signal<ShellView>({name:"",namespace:"",origin:"",uid:"",containers:[],container:"",shell:"auto",attach:false,loading:true,started:false,active:false,running:false,exitedCleanly:false,status:"",message:""});
  const command=signal<ShellCommand>({sequence:0,action:""});
  const send=(action:string,value?:string)=>command.set({sequence:command().sequence+1,action,value});
  const identity=()=>`${model().origin} / ${model().namespace} / ${model().name} · UID ${model().uid}`;
  // The workspace asks before closing a shell that is still running. Closing an
  // attached session only detaches, so it never asks.
  effect(()=>props.onRunning?.(model().running&&!model().attach));
  // A shell that exits cleanly closes like Close (once, after this update);
  // a failed exit stays to be read.
  let closing=false;
  effect(()=>{ if(model().exitedCleanly&&!closing){ closing=true; setTimeout(()=>props.onClose(),0); } });
  const shellLabel=()=>model().shell==="auto"?"Auto":model().shell.replace("/bin/","");
  const kind=()=>model().attach?"Attach":"Shell";
  const usable=()=>model().containers.filter(c=>c.running&&(!model().attach||c.stdin));
  return <PodShellHost sessionId={props.id} active={props.active} command={command()} onChange={({value})=>model.set(value)} class="flex-1 min-w-0 min-h-0">
    <View class="flex-1 min-w-0 min-h-0 bg-background border-t border-line">
      <PodShellToolbar active={props.active}>
        <View class="h-10 px-3 flex items-center gap-2 min-w-0 border-b border-line">
          <WorkspaceIcon name="square-terminal" class="size-[14px] shrink-0"/>
          <Text role="header" accessibilityLabel={`${kind()} · ${identity()}`} tooltip={identity()} class={`${font.label} text-foreground truncate min-w-0 max-w-[280px]`}>{kind()} · {model().name}</Text>
          <Text tooltip={identity()} class={`${font.meta} text-muted-foreground truncate min-w-0 flex-1`}>{model().origin} / {model().namespace}</Text>
          <View class="min-w-0 shrink-0 max-w-[320px]"><Choice label={model().container||"Container"} accessibilityLabel={`${kind()} container`} tooltip="Container for a new session" value={model().container} disabled={model().loading||!usable().length}
            items={usable().map(c=>({value:c.name,title:`${c.name}${c.kind==="Container"?"":` · ${c.kind}`}`}))} onChoose={value=>send("container",value)}/></View>
          <If when={!model().attach}><View class="w-[88px] min-w-0 shrink-0"><Choice label={shellLabel()} accessibilityLabel="Shell executable" tooltip="Shell for a new session" value={model().shell} disabled={model().loading}
            items={[{value:"auto",title:"Auto · Bash / Ash / Sh"},{value:"/bin/bash",title:"Bash"},{value:"/bin/ash",title:"Ash"},{value:"/bin/sh",title:"Sh"}]} onChoose={value=>send("shell",value)}/></View></If>
          <If when={model().running&&!model().attach} else={<Text tooltip={model().status} class={`${font.caption} text-muted-foreground shrink-0 max-w-[160px] truncate`}>{model().loading?"Connecting…":model().status}</Text>}>
            <View accessibilityLabel="Shell running" tooltip="Running" class="size-[6px] rounded-full bg-success shrink-0"/>
          </If>
          <If when={model().attach&&model().active}><Control compact label="Stop" accessibilityLabel="Stop attach" tooltip="Detach" icon="square" onPress={()=>send("stop")}/></If>
          <If when={model().started&&!model().active}><Control compact label={model().attach?"Reattach":"Retry"} icon="refresh-cw" onPress={()=>send("new")}/></If>
          <IconButton label={props.expanded?"Collapse shell":"Expand shell"} icon={props.expanded?"minimize-2":"maximize-2"} onPress={()=>send(props.expanded?"collapse":"expand")}/>
          <IconButton label="Close shell" tooltip={model().attach?"Detach and close (⌘W in terminal)":"End session and close (⌘W in terminal)"} icon="x" onPress={props.onClose}/>
        </View>
      </PodShellToolbar>
      <If when={model().message}><View class="px-3 py-2 bg-warning-surface"><Text class={`${font.caption} text-foreground select-text`}>{model().message}</Text></View></If>
      <If when={model().started} else={<View class="flex-1"/>}><PodShellTerminal active={props.active&&model().running} class="flex-1 min-w-0 min-h-0"/></If>
    </View>
  </PodShellHost>;
}
