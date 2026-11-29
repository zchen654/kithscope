import { FieldTree } from "./FieldTree";
import { effect, signal, Text, View, type JSX } from "nsh";
import { GroupedFacts } from "./GroupedFacts";
import { UsageHistory, WorkspaceSearch, type ResourceWorkflowView } from "kithscope/workspace";
import { Control, Empty, Inert, Section, font } from "./Controls";
import { DetailTable } from "./DetailTable";

type Detail=ResourceWorkflowView["detail"];
type Field=Detail["sections"][number]["fields"][number];
const matches=(field:Field,query:string)=>!query||`${field.group.join(" ")} ${field.name} ${field.value} ${field.path}`.toLowerCase().includes(query.toLowerCase());

type DetailSection=Detail["sections"][number];
/** A wide page's right rail: extra fact sections the search filters like the rest, then children hidden while finding. */
export type DetailRail={sections:DetailSection[];children?:JSX.Element};
/**
 * Fact sections under one find field: primary sections, then `children`, then
 * advanced ones. `grid` names sections whose facts sit two to a row; `rail` adds
 * a 300pt right column; `onValues` shows or hides literal values (kept in Rust);
 * `onOpen` opens a resource a field names, else such values read as plain text.
 */
export function DetailSections(props:{detail:Detail;loading?:boolean;identity?:string;onValues?:(show:boolean)=>void;onOpen?:(link:number)=>void;grid?:string[];rail?:DetailRail;children?:JSX.Element}) {
  const query=signal("");
  const inert=Inert();
  const identity=signal(props.identity);
  effect(()=>{if(identity()!==props.identity){identity.set(props.identity);query.set("");}});
  const sectionMatches=(s:DetailSection)=>(s.history&&!query())||s.fields.some(f=>matches(f,query()))||s.rows.some(r=>r.cells.some(f=>matches(f,query())));
  const open=():Opener|undefined=>props.onOpen?{open:props.onOpen,links:props.detail.links??[],owners:props.detail.owners??[]}:undefined;
  const fact=(section:()=>DetailSection)=><FactSection section={section()} query={query()} identity={props.identity} onValues={props.onValues} opener={open()} pairs={!!props.grid?.includes(section().title)}/>;
  return <View>
    <WorkspaceSearch disabled={inert()} findShortcut label="Find detail fields" placeholder="Find fields or values" value={query()} onChange={({value})=>query.set(value)} class="h-8 mb-4"/>
    {/* The main column never remounts when the rail comes and goes with the page width. */}
    <View class="flex items-start gap-[14px]"><View class="flex-1 min-w-0">
      <Each of={props.detail.sections.filter(s=>!s.advanced&&sectionMatches(s))} key={s=>s.title}>{section=>fact(section)}</Each>
      <If when={!query()}>{props.children}</If>
      <Each of={props.detail.sections.filter(s=>s.advanced&&sectionMatches(s))} key={s=>s.title}>{section=>fact(section)}</Each>
      <If when={!props.detail.sections.length}><Empty message={props.loading?"Loading details":"No details reported"}/></If>
      <If when={!!query()&&!props.detail.sections.some(sectionMatches)&&!props.rail?.sections.some(sectionMatches)}><Empty message="No detail fields match"/></If>
      <If when={props.detail.limited}><Text class={`${font.caption} text-warning mb-4`}>Overview is bounded; see YAML</Text></If>
    </View>
    <If when={props.rail}>{rail=><View accessibilityLabel="Resource summary" class="w-[300px] shrink-0">
      <If when={!query()}>{rail().children}</If>
      <Each of={rail().sections.filter(sectionMatches)} key={s=>s.title}>{section=>fact(section)}</Each>
    </View>}</If>
    </View>
  </View>;
}
/** Opens a field's linked resource; `links` carry the last failure to open each; `owners` is the controller chain a `chain` field draws. */
export type Opener={open:(link:number)=>void;links:Detail["links"];owners:number[]};
function FactSection(props:{section:Detail["sections"][number];query:string;identity?:string;onValues?:(show:boolean)=>void;opener?:Opener;pairs?:boolean}) {
  // Usage with a history is drawn natively: its range control and charts.
  return <If when={props.section.history} else={<Facts section={props.section} query={props.query} identity={props.identity} onValues={props.onValues} opener={props.opener} pairs={props.pairs}/>}><UsageHistory/></If>;
}
function Facts(props:{section:Detail["sections"][number];query:string;identity?:string;onValues?:(show:boolean)=>void;opener?:Opener;pairs?:boolean}) {
  const protectedValues=()=>props.section.fields.some(f=>f.tone==="protected"||f.tone==="revealed");
  const shown=()=>props.section.fields.some(f=>f.tone==="revealed");
  return <View class="mb-5"><Section title={props.section.title} last><View class="gap-1">
    <If when={props.section.note}><Text class={`${font.caption} text-muted-foreground mb-2`}>{props.section.note}</Text></If>
    <If when={protectedValues()}><View class="flex items-center gap-2 mb-2">
      <If when={!props.onValues}><Text class={`${font.caption} text-muted-foreground flex-1 min-w-0`}>Literal values are hidden. Inspect them in YAML.</Text></If>
      <If when={props.onValues}>{onValues=><Control compact outlined label={shown()?"Hide values":"Show values"} accessibilityLabel={shown()?"Hide environment values":"Show environment values"} onPress={()=>onValues()(!shown())}/>}</If>
    </View></If>
    <If when={props.section.hierarchy} else={<GroupedFacts fields={props.section.fields.filter(f=>matches(f,props.query))} showPaths={!!props.query} pairs={props.pairs} opener={props.opener}/>}><FieldTree title={props.section.title} fields={props.section.fields.filter(f=>matches(f,props.query))} query={props.query} identity={props.identity}/></If>
    <If when={props.section.rows.length>0}><DetailTable section={props.section} query={props.query} identity={props.identity} opener={props.opener}/></If>
  </View></Section></View>;
}
