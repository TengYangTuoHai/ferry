import { signal, Text, View } from "nsh";
import { Button, Dialog } from "nsh/base";
import { colors, secondaryButtonStyle } from "./theme";

export function EditorEncodingDialog(props: {
  encoding: string;
  bom: boolean;
  lineEnding: string;
  onApply: (encoding: string, bom: boolean, lineEnding: string) => void;
  onClose: () => void;
}) {
  const encoding = signal(props.encoding);
  const bom = signal(props.bom);
  const lineEnding = signal(props.lineEnding);

  const chip = (label: string, active: boolean, onPress: () => void, testID: string) => (
    <Button
      testID={testID}
      onPress={onPress}
      style={{
        ...secondaryButtonStyle,
        height: 30,
        borderColor: active ? colors.accent : colors.border,
      }}
    >
      <Text style={{ color: active ? colors.accent : colors.text, fontSize: 11 }}>{label}</Text>
    </Button>
  );

  return (
    <Dialog
      open={true}
      onOpenChange={(e) => {
        if (!e.open) props.onClose();
      }}
      style={{
        width: 420,
        margin: "auto",
        backgroundColor: colors.panel,
        borderWidth: 1,
        borderColor: colors.border,
        borderRadius: 12,
        padding: 20,
      }}
      backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
    >
      <View style={{ flexDirection: "column" }}>
        <Text style={{ color: colors.text, fontSize: 15, fontWeight: "bold", marginBottom: 10 }}>
          保存编码与换行
        </Text>
        <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 6 }}>编码</Text>
        <View style={{ flexDirection: "row", gap: 6, marginBottom: 12 }}>
          {chip("UTF-8", encoding() === "utf-8", () => encoding.set("utf-8"), "encoding-utf-8")}
          {chip("UTF-16 LE", encoding() === "utf-16le", () => encoding.set("utf-16le"), "encoding-utf-16le")}
          {chip("UTF-16 BE", encoding() === "utf-16be", () => encoding.set("utf-16be"), "encoding-utf-16be")}
          {chip("GBK", encoding() === "gbk", () => encoding.set("gbk"), "encoding-gbk")}
        </View>
        <Text style={{ color: colors.muted, fontSize: 11, marginBottom: 6 }}>换行符</Text>
        <View style={{ flexDirection: "row", gap: 6, marginBottom: 12 }}>
          {chip("LF", lineEnding() === "lf", () => lineEnding.set("lf"), "eol-lf")}
          {chip("CRLF", lineEnding() === "crlf", () => lineEnding.set("crlf"), "eol-crlf")}
          {chip("CR", lineEnding() === "cr", () => lineEnding.set("cr"), "eol-cr")}
        </View>
        <Button
          testID="encoding-bom"
          disabled={encoding() === "gbk"}
          onPress={() => bom.set(!bom())}
          style={{
            ...secondaryButtonStyle,
            height: 30,
            alignSelf: "flex-start",
            marginBottom: 12,
            borderColor: bom() ? colors.accent : colors.border,
          }}
        >
          <Text style={{ color: bom() ? colors.accent : colors.muted, fontSize: 11 }}>
            {bom() ? "✓ " : ""}写入 BOM
          </Text>
        </Button>
        <Text style={{ color: colors.faint, fontSize: 10, marginBottom: 12 }}>
          只影响保存时的字节；编辑区始终以换行 LF 显示。GBK 不支持 BOM。
        </Text>
        <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
          <Button onPress={props.onClose} style={secondaryButtonStyle}>
            <Text style={{ color: colors.text, fontSize: 12 }}>取消</Text>
          </Button>
          <Button
            testID="encoding-apply"
            onPress={() => props.onApply(encoding(), bom(), lineEnding())}
            style={{ ...secondaryButtonStyle, borderColor: colors.accent }}
          >
            <Text style={{ color: colors.accent, fontSize: 12 }}>应用</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
