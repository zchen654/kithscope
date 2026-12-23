import { effect, signal, Text, View } from "nsh";
import { DataTable } from "nsh/base";
import { type ResourceWorkflowView } from "kithscope/workspace";
import { font } from "./Controls";
import type { Opener } from "./DetailSections";
import { Linked } from "./GroupedFacts";

type Section = ResourceWorkflowView["detail"]["sections"][number];
/** A native table with keyboard cell selection; the selected cell's full text shows below, and opens the resource it names (`opener`). */
export function DetailTable(props:{section:Section;query:string;identity?:string;opener?:Opener}) {
  const selected=signal<{row:number;column:number}|null>(null);
  const query=signal(props.query);
  const identity=signal(props.identity);
  effect(()=>{if(query()!==props.query||identity()!==props.identity){query.set(props.query);identity.set(props.identity);selected.set(null);}});
  const rows=()=>props.section.rows.filter(row=>!props.query||row.cells.some(f=>`${f.name} ${f.value} ${f.path}`.toLowerCase().includes(props.query.toLowerCase())));
  const cell=()=>{const s=selected();return s?rows()[s.row]?.cells[s.column]:null;};
  // A cell whose value warns draws in the warning or danger text colour, as a list cell does.
  const toned=()=>props.section.rows.some(row=>row.cells.some(c=>c.tone==="warning"||c.tone==="danger"));
  const tone=(row:number,column:number)=>rows()[row]?.cells[column]?.tone??"";
  // The last column takes the room the others leave, so rows span the card.
  const width=signal(0);
  // Columns narrow to fit the card (never under 96pt) before the table scrolls sideways.
  const widths=()=>{const preferred:number[]=props.section.columns.map((_,i)=>i===0?160:144);const room=width()-2;const total=preferred.reduce((a,b)=>a+b,0);
    const base=room>0&&total>room?preferred.map(w=>Math.max(96,Math.floor(w*room/total))):preferred;const rest=base.slice(0,-1).reduce((a,b)=>a+b,0);
    if(base.length)base[base.length-1]=Math.max(base[base.length-1],Math.floor(room-rest));return base;};
  return <View class="gap-2" onLayout={({bounds})=>{if(Math.abs(width()-bounds.size.width)>=4)width.set(bounds.size.width);}}>
    <DataTable accessibilityLabel={`${props.section.title} detail table`} columns={props.section.columns.map((title,i)=>({key:String(i),title,width:widths()[i],minWidth:96,sortable:false}))} data={rows().map(row=>row.cells.map(c=>c.value))}
      rowHeight={32} headerHeight={32} fontSize={13} style={{height:32+Math.min(rows().length,8)*32+14}}
      rowSelectable={false} columnSelectable={false} cellSelectable rowHeader={false} movableColumns={false} resizableColumns stripe={false}
      classes={{root:"bg-background text-foreground border border-line rounded",header:"bg-surface border-b border-line",headerCell:"px-3 text-[12px] text-muted-foreground",cell:"px-3",row:"border-b border-line",rowHover:"bg-hover",rowSelected:"bg-selection",cellSelected:"bg-selection border border-primary",resizeHandle:"w-full h-full cursor-ew-resize border-r border-line group-hover:border-r-2 group-hover:border-primary group-active:border-r-2 group-active:border-primary"}}
      renderCell={toned()?(c=>{const t=tone(c.row,c.column);return <Text class="flex-1 min-w-0 truncate leading-[32px]" classList={{"text-warning":t==="warning","text-destructive":t==="danger"}}>{c.text}</Text>;}):undefined}
      onSelectionChange={({selection})=>selected.set(selection?.row!=null&&selection.column!=null?{row:selection.row,column:selection.column}:null)}/>
    <If when={rows().length>8}><Text class={`${font.meta} text-muted-foreground`}>{rows().length} rows</Text></If>
    <If when={!!props.query}><Each of={rows().flatMap(r=>r.cells.filter(f=>`${f.name} ${f.value} ${f.path}`.toLowerCase().includes(props.query.toLowerCase())))} key={f=>f.id}>{field=><Text class={`${font.meta} font-mono text-muted-foreground select-text`}>{field().path}</Text>}</Each></If>
    <If when={cell()} else={<View/>}>
      <View class="gap-1"><Text class={`${font.caption} text-muted-foreground`}>{cell()?.name}</Text><If when={(cell()?.link??0)>0?props.opener:undefined} else={<Text class={`${font.body} select-text`}>{cell()?.value}</Text>}>{opener=><Linked field={cell()!} opener={opener()}/>}</If><Text class={`${font.meta} font-mono text-muted-foreground select-text`}>{cell()?.path}</Text></View>
    </If>
  </View>;
}
