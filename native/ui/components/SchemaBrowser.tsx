import { computed, effect, signal, Scroll, Text, View } from "nsh";
import type { TreeItem } from "nsh/base";
import { OutlineTree } from "./OutlineTree";
import { ResourceWorkflowDocument, WorkspaceSearch, type ResourceWorkflowView } from "kithscope/workspace";
import { Choice, Control, DocumentPager, Empty, FormatChoice, Inert, font } from "./Controls";
import type { SendWorkflow } from "../pages/ResourceWorkflow";

/** Published field hierarchy. Rust resolves/bounds it; native Tree owns navigation. */
export function SchemaBrowser(props:{model:ResourceWorkflowView;send:SendWorkflow}) {
  const raw=signal(false), query=signal(""), expanded=signal(["1"]), selected=signal("1");
  const inert=Inert();
  let identity="";
  effect(()=>{const next=`${props.model.resource?.origin}:${props.model.resource?.uid}:${props.model.schema.version}`;if(next!==identity){identity=next;query.set("");expanded.set(["1"]);selected.set("1");}});
  const node=()=>props.model.schema.nodes.find(n=>String(n.id)===selected());
  const items=computed<TreeItem[]>(()=>{
    const nodes=props.model.schema.nodes;
    const byId=new Map(nodes.map(n=>[n.id,n]));
    const visible=new Set<number>();
    for(const n of nodes)if(!query()||`${n.name} ${n.path} ${n.valueType} ${n.description} ${n.constraints}`.toLowerCase().includes(query().toLowerCase())){
      let id=n.id;while(id&&!visible.has(id)){visible.add(id);id=byId.get(id)?.parent??0;}
    }
    const rows=new Map<number,TreeItem>();
    for(const n of nodes)if(visible.has(n.id))rows.set(n.id,{id:String(n.id),label:`${n.name} · ${n.valueType}${n.required?" · required":""}`,children:[]});
    const roots:TreeItem[]=[];
    for(const n of nodes){const item=rows.get(n.id);if(!item)continue;const parent=rows.get(n.parent);if(parent)parent.children!.push(item);else roots.push(item);}
    return roots;
  });
  return <View class="flex-1 min-h-0 gap-2">
    <View class="px-4 pt-3 gap-2 shrink-0">
      <View class="flex items-center gap-2 min-w-0"><Text class={`${font.body} flex-1 min-w-0 truncate`}>{props.model.schema.kind} {props.model.schema.version}</Text><Control outlined compact label={raw()?"Show fields":"Raw schema"} selected={raw()} onPress={()=>raw.set(!raw())}/></View>
      <If when={props.model.schema.versions.length>0}><Choice outlined label={`Version ${props.model.schema.version}`} accessibilityLabel="Schema version" value={props.model.schema.version} items={props.model.schema.versions.map(v=>({value:v.name,title:`${v.name}${v.storage?" · storage":""}${v.served===false?" · not served":""}${v.deprecated?" · deprecated":""}`}))} onChoose={value=>props.send("selectSchemaVersion",{value})}/></If>
      <If when={props.model.schema.versions.length>0}><View class="items-start"><Control outlined compact label={`Browse ${props.model.schema.kind} instances`} accessibilityLabel="Browse resource instances" disabled={props.model.instancesType==null} tooltip={props.model.instancesType==null?"Not served on this connection":undefined} onPress={()=>props.send("browseInstances")}/></View></If>
      <If when={raw()} else={<WorkspaceSearch findShortcut disabled={inert()} label="Find schema fields" placeholder="Find fields or descriptions" value={query()} onChange={({value})=>query.set(value)}/>}><FormatChoice format={props.model.documentFormat} accessibilityLabel="Document format" onChoose={value=>props.send("setFormat",{value})}/></If>
      <If when={props.model.schema.message}><Text class={`${font.caption} text-muted-foreground select-text`}>{props.model.schema.message}</Text></If>
      <If when={props.model.schema.limited&&!raw()}><Text class={`${font.caption} text-warning`}>Field outline is bounded; see Raw schema</Text></If>
    </View>
    <If when={raw()} else={<View class="flex-1 min-h-0">
      <If when={items().length>0} else={<Empty message={query()?"No schema fields match":"No field schema reported"}/>}>
        <OutlineTree label="Resource schema fields" items={items()} expanded={query()?props.model.schema.nodes.map(n=>String(n.id)):expanded()} selected={selected()} onExpanded={ids=>expanded.set(ids)} onSelected={id=>selected.set(id)}/>
      </If>
      <If when={node()}><Scroll class="max-h-[240px] shrink-0 border-t border-line"><View class="px-4 py-3 gap-2">
        <Text class={`${font.label} select-text`}>{node()?.name} · {node()?.valueType}{node()?.required?" · required":""}</Text>
        <Text class={`${font.meta} font-mono text-muted-foreground select-text`}>Field pattern: {node()?.path}</Text>
        <If when={node()?.description}><Text class={`${font.body} select-text`}>{node()?.description}</Text></If>
        <If when={node()?.constraints}><Text class={`${font.caption} font-mono select-text`}>{node()?.constraints}</Text></If>
        <Text class={`${font.meta} font-mono text-muted-foreground select-text`}>Schema source: {node()?.source}</Text>
      </View></Scroll></If>
    </View>}><ResourceWorkflowDocument class="flex-1 min-h-0"/></If>
    <If when={raw()}><DocumentPager inset="px-4" offset={props.model.documentOffset} total={props.model.documentTotal} next={props.model.documentNextOffset} onPage={offset=>props.send("documentPage",{offset})}/></If>
  </View>;
}
