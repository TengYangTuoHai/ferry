import { cleanup, signal, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import { colors, dialogStyle, inputStyle, primaryButtonStyle, secondaryButtonStyle } from "./theme";

/** Matches the backend keyboard-interactive timeout in `ssh.rs` (300 s). */
const AUTH_TIMEOUT_SECS = 300;

export interface AuthPrompt {
  prompt: string;
  echo: boolean;
}

export interface AuthPromptRequest {
  id: number;
  name: string;
  instructions: string;
  prompts: AuthPrompt[];
}

export function AuthPromptDialog(props: { request: AuthPromptRequest; onDone: () => void }) {
  const answers = props.request.prompts.map(() => signal(""));
  const busy = signal(false);
  const remaining = signal(AUTH_TIMEOUT_SECS);
  let finished = false;

  const done = () => {
    if (finished) return;
    finished = true;
    props.onDone();
  };

  const submit = () => {
    if (busy() || finished) return;
    busy.set(true);
    Ferry.respondAuth(props.request.id, JSON.stringify(answers.map((a) => a())));
    done();
  };

  const cancel = () => {
    if (finished) return;
    Ferry.cancelAuth(props.request.id);
    done();
  };

  const timer = setInterval(() => {
    const next = remaining() - 1;
    if (next <= 0) {
      clearInterval(timer);
      cancel();
    } else {
      remaining.set(next);
    }
  }, 1000);
  cleanup(() => clearInterval(timer));

  return (
    <Dialog
      open={true}
      onOpenChange={(e) => {
        if (!e.open) cancel();
      }}
      style={dialogStyle(460)}
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
    >
      <View style={{ flexDirection: "column" }}>
        <Text style={{ color: colors.text, fontSize: 16, fontWeight: "bold", marginBottom: 4 }}>
          SSH 交互式认证
        </Text>
        <If when={props.request.name || props.request.instructions}>
          <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 12 }}>
            {props.request.name}
            {props.request.name && props.request.instructions ? " · " : ""}
            {props.request.instructions}
          </Text>
        </If>

        <Each of={props.request.prompts} key="index">
          {(item, index) => {
            const i = index();
            const prompt = item();
            return (
              <View style={{ flexDirection: "column", marginBottom: 12 }}>
                <Text style={{ color: colors.muted, fontSize: 12, marginBottom: 6 }}>{prompt.prompt}</Text>
                <Input
                  testID={`auth-prompt-${i}`}
                  value={answers[i]()}
                  onChange={(e) => answers[i].set(e.value)}
                  masked={!prompt.echo}
                  autoCapitalize="none"
                  autoCorrect={false}
                  autoFocus={i === 0}
                  onSubmit={submit}
                  placeholder={prompt.echo ? "" : "输入后提交"}
                  style={inputStyle}
                />
              </View>
            );
          }}
        </Each>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, marginTop: 6 }}>
          <Text style={{ color: colors.faint, fontSize: 10, flex: 1 }}>
            剩余 {Math.floor(remaining() / 60)}:{String(remaining() % 60).padStart(2, "0")} 超时自动取消
          </Text>
          <Button testID="auth-cancel" onPress={cancel} style={secondaryButtonStyle}>
            <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
          </Button>
          <Button testID="auth-submit" onPress={submit} style={primaryButtonStyle}>
            <Text style={{ color: "#fff", fontSize: 12, fontWeight: "bold" }}>提交</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
