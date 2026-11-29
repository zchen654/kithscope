import { Text, View } from "nsh";
import { Tree, type TreeItem } from "nsh/base";
import { WorkspaceIcon } from "kithscope/workspace";
import { font, Inert } from "./Controls";

/** App styling for native outlines; Tree retains focus, expansion and selection. */
export function OutlineTree(props:{label:string;items:TreeItem[];expanded:string[];selected:string|null;onExpanded:(ids:string[])=>void;onSelected:(id:string)=>void;height?:number}) {
  const inert=Inert();
  return <Tree accessibilityLabel={props.label} class={props.height==null?"flex-1 min-h-[120px]":"shrink-0"} style={props.height==null?undefined:{height:props.height}} items={props.items} expanded={props.expanded} selected={props.selected} disabled={inert()} onExpandedChange={({expanded})=>props.onExpanded(expanded)} onSelectedChange={({selected})=>props.onSelected(selected)}
    itemClass="group h-8 rounded text-foreground hover:bg-hover selected:bg-selection focus-visible:outline-2 focus-visible:outline-ring" listClass="px-4"
    renderItem={entry=><View class="flex items-center gap-2 h-8 min-w-0" style={{paddingLeft:entry.depth*14+6}}><If when={entry.folder} else={<View class="size-3 shrink-0"/>}><WorkspaceIcon name="chevron-right" class="size-3 shrink-0 group-aria-expanded:rotate-90"/></If><Text class={`${font.caption} truncate flex-1 min-w-0`}>{entry.label}</Text></View>}/>;
}
