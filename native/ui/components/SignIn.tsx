import { Clipboard, signal, Scroll, Text, View } from "nsh";
import { Progress } from "nsh/base";
import { SignInField, SignInHost, type SignInCommand, type SignInView } from "kithscope/workspace";
import { CheckOption, Control, Sheet, font } from "./Controls";

const closed:SignInView={open:false,title:"",subtitle:"",url:"",code:"",output:"",waiting:"",running:false,input:false,error:"",status:"",terminal:false,retry:false,recovery:"",recoveryAction:"",recoveryEnvironment:"",remembered:false,remember:false};

/** Interactive sign-in for a credential plugin: a device code or a prompt,
 *  and for `aws eks get-token` the AWS recovery its failure needs: the CLI's
 *  sign-in, a credential check, or a terminal on the helper's profile.
 *  Rust runs the approved commands; the typed line stays in the native field. */
export function SignIn() {
  const model=signal<SignInView>(closed);
  const command=signal<SignInCommand>({sequence:0,action:""});
  const showOutput=signal(false);
  const send=(action:string)=>command.set({sequence:command().sequence+1,action});
  // Raw output folds away once a page or code was found in it.
  const parsed=()=>!!(model().url||model().code);
  return <View><SignInHost command={command()} onChange={({value})=>{if(!value.open)showOutput.set(false);model.set(value);}}/>
    <If when={model().open}><Sheet label={model().title} width="w-[520px]" class="max-h-[85%]" onClose={()=>send("cancel")}>
      <View class="gap-[2px]">
        <Text role="header" class={`${font.title} text-foreground`}>{model().title}</Text>
        <Text class={`${font.caption} font-mono text-muted-foreground select-text`}>{model().subtitle}</Text>
      </View>
      <If when={model().url}>
        <View accessibilityLabel="Device code" class="gap-3 p-[14px] rounded-[11px] bg-raised border border-line">
          <Text class={`${font.bodyStrong} text-foreground`}>{model().code?"Open this page and enter the code":"Open this page"}</Text>
          <If when={model().code}>
            <Text class="text-[22px] leading-[28px] font-semibold font-mono tracking-wider text-foreground select-text">{model().code}</Text>
          </If>
          <Text class={`${font.caption} font-mono text-muted-foreground select-text`}>{model().url}</Text>
          <View class="flex-row items-center gap-2">
            <If when={model().code}><Control compact variant="primary" label="Copy code and open" onPress={()=>{Clipboard.writeText(model().code);send("open");}}/></If>
            <If when={!model().code}><Control compact variant="primary" label="Open" accessibilityLabel="Open sign-in link" onPress={()=>send("open")}/></If>
            <Control compact outlined label="Copy link" accessibilityLabel="Copy sign-in link" onPress={()=>{Clipboard.writeText(model().url);}}/>
            <If when={model().code}><Control compact outlined label="Copy code" onPress={()=>{Clipboard.writeText(model().code);}}/></If>
          </View>
        </View>
      </If>
      <If when={model().output}>
        <If when={parsed()}>
          <View class="flex-row"><Control compact label={showOutput()?"Hide output":"Show output"} onPress={()=>showOutput.set(!showOutput())}/></View>
        </If>
        <If when={!parsed()||showOutput()}>
          <Scroll class="max-h-[200px] rounded-md bg-muted/50"><Text class={`${font.caption} font-mono text-muted-foreground select-text p-3`}>{model().output}</Text></Scroll>
        </If>
      </If>
      <If when={model().input}>
        <View class="flex-row items-center gap-2">
          <View class="flex-1 min-w-0"><SignInField disabled={false}/></View>
          <Control compact outlined label="Send" accessibilityLabel="Send sign-in input" onPress={()=>send("send")}/>
        </View>
      </If>
      <If when={model().running}>
        <View class="flex-row items-center gap-2">
          <Progress indeterminate accessibilityLabel={model().waiting} class="w-6 h-[2px]" trackClass="h-[2px] w-full rounded-full bg-muted" indicatorClass="h-[2px] w-1/2 rounded-full bg-muted-foreground"/>
          <Text class={`${font.caption} text-muted-foreground`}>{model().waiting}</Text>
        </View>
      </If>
      <If when={model().error}><Text class={`${font.caption} text-destructive select-text`}>{model().error}</Text></If>
      <If when={model().status}><Text class={`${font.caption} text-foreground select-text`}>{model().status}</Text></If>
      <If when={model().recovery}>
        <View accessibilityLabel="Provider sign-in" class="gap-2 p-[14px] rounded-[11px] bg-raised border border-line">
          <Text class={`${font.caption} font-mono text-foreground select-text`}>{model().recovery}</Text>
          <If when={model().recoveryEnvironment}><Text class={`${font.caption} text-muted-foreground select-text`}>{`Environment: ${model().recoveryEnvironment}`}</Text></If>
          <If when={!model().remembered}>
            <CheckOption label="Remember" accessibilityLabel="Remember this approval" checked={model().remember} onChange={checked=>send(checked?"remember":"forget")}/>
          </If>
        </View>
      </If>
      <View class="flex justify-end gap-2">
        <Control label="Cancel" accessibilityLabel="Cancel sign-in" onPress={()=>send("cancel")}/>
        <If when={model().terminal}><Control label="Open Terminal" accessibilityLabel="Open Terminal on this profile" onPress={()=>send("terminal")}/></If>
        <If when={model().retry}><Control label="Try again" variant="primary" onPress={()=>send("retry")}/></If>
        <If when={model().recovery}><Control label={model().recoveryAction==="Check AWS credentials"?"Run credential check":"Run sign-in command"} variant="primary" onPress={()=>send("recover")}/></If>
      </View>
    </Sheet></If>
  </View>;
}
