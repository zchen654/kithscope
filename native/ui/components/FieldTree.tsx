import { computed, effect, signal, Text, View } from "nsh";
import type { TreeItem } from "nsh/base";
import type { ResourceWorkflowView } from "kithscope/workspace";
import { OutlineTree } from "./OutlineTree";
import { font } from "./Controls";
type Field=ResourceWorkflowView["detail"]["sections"][number]["fields"][number];

/** Hierarchy from already masked, bounded API fields; no resource body enters JS. */
export function FieldTree(props:{title:string;fields:Field[];query:string;identity?:string}) {
  const selected=signal<string|null>(null), expanded=signal<string[]|null>(null);
  let identity="",query="";
  effect(()=>{if(identity!==(props.identity??"")||query!==props.query){identity=props.identity??"";query=props.query;selected.set(null);expanded.set(null);}});
  const outline=computed(()=>{
    const roots:TreeItem[]=[], groups=new Map<string,TreeItem>(), leaves=new Map<string,Field>();
    let count=0,limited=false;
    for(const field of props.fields) {
      const parts=field.path.split("/").slice(1);let parent:TreeItem|undefined;let path="";
      for(let i=0;i<parts.length;i++) {
        if(count>=512){limited=true;break;}
        path+=`/${parts[i]}`;
        const leaf=i===parts.length-1;
        const id=leaf?`field:${field.path}${field.path.endsWith("…")?`:truncated:${field.id}`:""}`:`group:${path}`;
        let item=groups.get(id);
        if(!item){const name=parts[i].replace(/~1/g,"/").replace(/~0/g,"~")||field.name;item={id,label:leaf?`${name} · ${field.value}`:name,children:[]};groups.set(id,item);(parent?parent.children!:roots).push(item);count++;}
        if(leaf)leaves.set(id,field);parent=item;
      }
      if(limited)break;
    }
    return {roots,leaves,groups,limited};
  });
  const open=()=>props.query?[...outline().groups.keys()]:expanded()??[...outline().groups.keys()];
  const visible=()=>{let count=0;const expanded=new Set(open());const visit=(items:TreeItem[])=>{for(const item of items){count++;if(expanded.has(item.id))visit(item.children??[]);}};visit(outline().roots);return count;};
  const field=()=>selected()?outline().leaves.get(selected()!):undefined;
  return <View class="gap-2">
    <OutlineTree label={`${props.title} fields`} items={outline().roots} expanded={open()} selected={selected()} height={Math.min(Math.max(visible(),1),10)*32+8} onExpanded={ids=>expanded.set(ids)} onSelected={id=>selected.set(id)}/>
    <If when={field()}><View class="gap-1 px-2 py-2 border-t border-line"><Text class={`${font.caption} text-muted-foreground select-text`}>{field()?.name}</Text><Text class={`${font.body} select-text`}>{field()?.value}</Text><Text class={`${font.meta} font-mono text-muted-foreground select-text`}>{field()?.path}</Text></View></If>
    <If when={outline().limited}><Text class={`${font.caption} text-warning`}>Field outline is bounded</Text></If>
  </View>;
}
