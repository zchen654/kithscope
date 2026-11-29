import { computed, Text, View } from "nsh";
import type { ResourceWorkflowView } from "kithscope/workspace";
import { Control, font } from "./Controls";
import type { Opener } from "./DetailSections";
type Field=ResourceWorkflowView["detail"]["sections"][number]["fields"][number];
type Group={title:string;groups:Group[];fields:Field[]};
/**
 * Facts under their group headings, each heading once. `pairs` lays the facts
 * out two to a row; `opener` makes a value naming a resource open it.
 */
export function GroupedFacts(props:{fields:Field[];showPaths:boolean;pairs?:boolean;opener?:Opener}) {
 const root=computed(()=>{const root:Group={title:"",groups:[],fields:[]};for(const field of props.fields){let current=root;for(const title of field.group){let child=current.groups.find(g=>g.title===title);if(!child){child={title,groups:[],fields:[]};current.groups.push(child);}current=child;}current.fields.push(field);}return root;});
 return <FactGroup group={root()} depth={0} showPaths={props.showPaths} pairs={props.pairs} opener={props.opener}/>;
}
function FactGroup(props:{group:Group;depth:number;showPaths:boolean;pairs?:boolean;opener?:Opener}) {
 return <View class="min-w-0">
  <If when={props.group.title}><Text class={`${font.bodyStrong} text-foreground select-text mt-3 mb-1`}>{props.group.title}</Text></If>
  <If when={props.pairs} else={<Each of={props.group.fields} key={f=>f.id}>{field=><FactRow field={field()} showPaths={props.showPaths} opener={props.opener}/>}</Each>}>
   <Each of={pairsOf(props.group.fields)} key={pair=>pair[0].id}>{pair=><View class="flex items-start gap-7 min-w-0">
    <View class="flex-1 min-w-0"><FactRow field={pair()[0]} showPaths={props.showPaths} opener={props.opener}/></View>
    <View class="flex-1 min-w-0"><If when={pair()[1]}>{field=><FactRow field={field()} showPaths={props.showPaths} opener={props.opener}/>}</If></View>
   </View>}</Each>
  </If>
  <Each of={props.group.groups} key={g=>g.title}>{group=><FactGroup group={group()} depth={props.depth+1} showPaths={props.showPaths} opener={props.opener}/>}</Each>
 </View>;
}
const pairsOf=(fields:Field[])=>fields.reduce<Field[][]>((rows,f,i)=>{if(i%2===0)rows.push([f]);else rows[rows.length-1].push(f);return rows;},[]);
/** A selector or label set: one `key=value` per line, drawn as chips. */
function Labels(props:{value:string}) {
 return <View class="flex flex-row flex-wrap gap-1 min-w-0"><Each of={props.value.split("\n")} key={label=>label}>{label=><View class="h-5 px-2 flex items-center rounded bg-surface border border-line shrink min-w-0 max-w-full"><Text class={`${font.caption} text-foreground select-text shrink min-w-0 truncate`}>{label()}</Text></View>}</Each></View>;
}
/** A value naming another resource opens it; a failure to open stays beside it. */
export function Linked(props:{field:Field;opener:Opener}) {
 return <LinkControl link={props.field.link} label={props.field.value} accessibilityLabel={`Open ${props.field.name} ${props.field.value}`} opener={props.opener}/>;
}
function LinkControl(props:{link:number;label:string;accessibilityLabel:string;opener:Opener}) {
 const error=()=>props.opener.links[props.link-1]?.error??"";
 return <View class="gap-1 items-start min-w-0">
  <Control outlined compact icon="arrow-right" label={props.label} accessibilityLabel={props.accessibilityLabel} onPress={()=>props.opener.open(props.link)}/>
  <If when={error()}><Text class={`${font.caption} text-warning select-text`}>{error()}</Text></If>
 </View>;
}
/** The UID-checked controller chain: one control per owner, nearest first (`ReplicaSet web-6d4f → Deployment web`). */
function Chain(props:{field:Field;opener:Opener}) {
 const owners=()=>props.opener.owners.filter(link=>props.opener.links[link-1]);
 return <View class="flex flex-row flex-wrap items-center gap-[6px] min-w-0"><Each of={owners()} key={link=>link}>{link=>{const target=()=>props.opener.links[link()-1];const label=()=>`${target().kind} ${target().name}`;return <View class="flex flex-row items-center gap-[6px] min-w-0">
  <If when={owners().indexOf(link())>0}><Text class={`${font.caption} text-muted-foreground`}>→</Text></If>
  <LinkControl link={link()} label={label()} accessibilityLabel={`Open ${props.field.name} ${label()}`} opener={props.opener}/>
 </View>;}}</Each></View>;
}
function FactRow(props:{field:Field;showPaths:boolean;opener?:Opener}) {
 const field=()=>props.field;
 const value=()=><Text class={`${font.body} select-text`} classList={{"font-mono":field().tone==="revealed","text-foreground":field().tone!=="danger"&&field().tone!=="warning"&&field().tone!=="protected"&&field().value!=="—","text-muted-foreground":field().tone==="protected"||field().value==="—","text-destructive":field().tone==="danger","text-warning":field().tone==="warning"}}>{field().value}</Text>;
 return <View class="py-[6px] border-b border-line gap-1 min-w-0">
   <View class="flex items-start gap-3 min-w-0"><View class="w-[128px] shrink-0"><Text class={`${font.caption} leading-[18px] text-muted-foreground select-text`}>{field().name}</Text></View><View class="flex-1 min-w-0"><If when={field().link>0?props.opener:undefined} else={<If when={field().tone==="labels"&&field().value!=="—"} else={value()}><Labels value={field().value}/></If>}>{opener=><If when={field().tone==="chain"&&opener().owners.length>0} else={<Linked field={field()} opener={opener()}/>}><Chain field={field()} opener={opener()}/></If>}</If></View></View>
   <If when={props.showPaths}><Text class={`${font.meta} font-mono text-muted-foreground select-text`}>{field().path}</Text></If>
  </View>;
}
