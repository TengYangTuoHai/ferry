import { cleanup, computed, signal, Scroll, Text, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { Ferry } from "ferry-native";
import type { TransferJob } from "./model";
import { errorText, formatSize, transferStatusLabel } from "./model";
import { colors, dangerButtonStyle, inputStyle, monoFont, secondaryButtonStyle } from "./theme";

function progressPercent(job: TransferJob): number {
  if (job.total > 0) return Math.min(100, Math.round((job.transferred / job.total) * 100));
  return job.status === "done" ? 100 : 0;
}

function statusColor(job: TransferJob): string {
  switch (job.status) {
    case "done":
      return colors.green;
    case "error":
      return colors.danger;
    case "cancelled":
    case "skipped":
    case "paused":
      return colors.amber;
    case "running":
      return colors.accent;
    default:
      return colors.muted;
  }
}

function activeRank(job: TransferJob): number {
  switch (job.status) {
    case "running":
      return 0;
    case "queued":
    case "paused":
      return 1;
    default:
      return 2;
  }
}

/** Global transfer queue pill + dialog. Polls the native queue while mounted. */
export function TransferDock() {
  const jobs = signal<TransferJob[]>([]);
  const open = signal(false);
  const loadError = signal("");
  const speedLimit = signal("0");
  const speedMessage = signal("");
  const speedBusy = signal(false);

  const refresh = async () => {
    try {
      const raw = await Ferry.transferList();
      jobs.set(JSON.parse(raw) as TransferJob[]);
      loadError.set("");
    } catch (e) {
      loadError.set(errorText(e));
    }
  };

  const loadSpeedLimit = async () => {
    try {
      const kbps = await Ferry.transferSpeedLimit();
      speedLimit.set(String(Math.round(kbps)));
    } catch {
      // keep the current value
    }
  };

  void refresh();
  void loadSpeedLimit();
  const timer = setInterval(() => void refresh(), 700);
  cleanup(() => clearInterval(timer));

  const active = computed(
    () => jobs().filter((job) => job.status === "running" || job.status === "queued").length,
  );
  const paused = computed(() => jobs().filter((job) => job.status === "paused").length);
  const finished = computed(
    () => jobs().filter((job) => job.status !== "running" && job.status !== "queued").length,
  );
  const ordered = computed(() =>
    [...jobs()].sort((a, b) => activeRank(a) - activeRank(b) || (b.startedAt || b.finishedAt) - (a.startedAt || a.finishedAt)),
  );
  const hasJobs = computed(() => jobs().length > 0);
  const listHeight = computed(() => Math.min(420, Math.max(100, ordered().length * 112)));

  const cancel = async (id: string) => {
    try {
      await Ferry.transferCancel(id);
      await refresh();
    } catch (e) {
      loadError.set(errorText(e));
    }
  };
  const retry = async (id: string) => {
    try {
      await Ferry.transferRetry(id);
      await refresh();
    } catch (e) {
      loadError.set(errorText(e));
    }
  };
  const remove = async (id: string) => {
    try {
      await Ferry.transferRemove(id);
      await refresh();
    } catch (e) {
      loadError.set(errorText(e));
    }
  };
  const pauseJob = async (id: string) => {
    try {
      await Ferry.transferPause(id);
      await refresh();
    } catch (e) {
      loadError.set(errorText(e));
    }
  };
  const resumeJob = async (id: string) => {
    try {
      await Ferry.transferResume(id);
      await refresh();
    } catch (e) {
      loadError.set(errorText(e));
    }
  };
  const applySpeedLimit = async () => {
    const kbps = Number.parseInt(speedLimit(), 10);
    if (!Number.isFinite(kbps) || kbps < 0) {
      speedMessage.set("请输入 0 或正整数");
      return;
    }
    speedBusy.set(true);
    speedMessage.set("");
    try {
      await Ferry.transferSetSpeedLimit(kbps);
      speedLimit.set(String(kbps));
      speedMessage.set(kbps === 0 ? "已取消限速" : `已限制为 ${kbps} KB/s`);
    } catch (e) {
      speedMessage.set(errorText(e));
    } finally {
      speedBusy.set(false);
    }
  };
  const clearFinished = async () => {
    try {
      await Ferry.transferClearFinished();
      await refresh();
    } catch (e) {
      loadError.set(errorText(e));
    }
  };

  return (
    <View
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
        zIndex: 50,
        pointerEvents: "box-none",
      }}
    >
      <If when={hasJobs()}>
        <View style={{ position: "absolute", left: 16, bottom: 16, pointerEvents: "auto" }}>
          <Button
          testID="transfer-pill"
          onPress={() => {
            open.set(true);
            void loadSpeedLimit();
          }}
          style={{
            ...secondaryButtonStyle,
            height: 36,
            paddingLeft: 14,
            paddingRight: 14,
            backgroundColor: colors.panel,
            borderColor: active() > 0 ? colors.accent : colors.border,
            borderRadius: 18,
          }}
          hoverStyle={{ backgroundColor: colors.panelAlt }}
        >
            <Text style={{ color: active() > 0 ? colors.accent : colors.muted, fontSize: 12, fontWeight: "bold" }}>
              {active() > 0
                ? `⇅ ${active()} 个传输中${finished() > 0 ? ` · ${finished()} 个已完成` : ""}`
                : `⇅ 传输队列 · ${finished()} 个已完成`}
            </Text>
          </Button>
        </View>
      </If>

      <If when={open()}>
        <Dialog
          open={true}
          onOpenChange={(e) => {
            if (!e.open) open.set(false);
          }}
          style={{
            width: 640,
            margin: "auto",
            maxHeight: 560,
            backgroundColor: colors.panel,
            borderWidth: 1,
            borderColor: colors.border,
            borderRadius: 12,
            padding: 18,
            flexDirection: "column",
          }}
          backdropStyle={{ backgroundColor: "rgba(0, 0, 0, 0.58)" }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 10 }}>
            <Text style={{ color: colors.text, fontSize: 16, fontWeight: "bold", flex: 1 }}>传输队列</Text>
            <Button
              testID="transfer-clear"
              onPress={() => void clearFinished()}
              style={{ ...secondaryButtonStyle, height: 28, marginRight: 8 }}
            >
              <Text style={{ color: colors.muted, fontSize: 11 }}>清除已完成</Text>
            </Button>
            <Button onPress={() => open.set(false)} style={{ ...secondaryButtonStyle, height: 28 }}>
              <Text style={{ color: colors.text, fontSize: 11 }}>关闭</Text>
            </Button>
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 10 }}>
            <Text style={{ color: colors.muted, fontSize: 11, marginRight: 8 }}>全局限速</Text>
            <View style={{ width: 90 }}>
              <Input
                testID="transfer-speed"
                value={speedLimit()}
                onChange={(e) => speedLimit.set(e.value)}
                onSubmit={applySpeedLimit}
                placeholder="0"
                style={{ ...inputStyle, height: 28, fontSize: 12 }}
              />
            </View>
            <Text style={{ color: colors.faint, fontSize: 11, marginLeft: 6, flex: 1 }}>KB/s（0 = 不限速）</Text>
            <If when={speedMessage()}>
              <Text style={{ color: colors.muted, fontSize: 10, marginRight: 8 }}>{speedMessage()}</Text>
            </If>
            <Button
              testID="transfer-speed-apply"
              onPress={() => void applySpeedLimit()}
              style={{ ...secondaryButtonStyle, height: 26, paddingLeft: 10, paddingRight: 10 }}
            >
              <Text style={{ color: colors.accent, fontSize: 11 }}>{speedBusy() ? "…" : "应用"}</Text>
            </Button>
          </View>

          <If when={loadError()}>
            <Text style={{ color: colors.danger, fontSize: 11, marginBottom: 8 }}>{loadError()}</Text>
          </If>

          <Scroll style={{ height: listHeight() }}>
            <View style={{ flexDirection: "column", gap: 8 }}>
              <Each
                of={ordered()}
                key={(job) => `${job.id}:${job.status}:${job.transferred}:${job.total}:${job.error}`}
              >
                {(item) => {
                  const job = item();
                  const pct = progressPercent(job);
                  return (
                    <View
                      testID={`transfer-job-${job.id}`}
                      style={{
                        backgroundColor: colors.bg,
                        borderWidth: 1,
                        borderColor: job.status === "error" ? "#54313a" : colors.borderSoft,
                        borderRadius: 8,
                        padding: 10,
                        flexDirection: "column",
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", marginBottom: 5 }}>
                        <Text
                          style={{
                            color: job.direction === "upload" ? colors.green : colors.accent,
                            fontSize: 13,
                            fontWeight: "bold",
                            marginRight: 8,
                          }}
                        >
                          {job.direction === "upload" ? "↑" : "↓"}
                        </Text>
                        <Text style={{ color: colors.text, fontSize: 12, flex: 1, numberOfLines: 1 }}>{job.name}</Text>
                        <Text style={{ color: statusColor(job), fontSize: 11 }}>
                          {transferStatusLabel(job.status)}
                          {job.status === "running" ? ` · ${pct}%` : ""}
                        </Text>
                      </View>
                      <View
                        style={{
                          height: 4,
                          borderRadius: 2,
                          backgroundColor: colors.borderSoft,
                          overflow: "hidden",
                          marginBottom: 5,
                        }}
                      >
                        <View
                          style={{
                            height: 4,
                            width: `${job.status === "done" || job.status === "skipped" ? 100 : pct}%`,
                            backgroundColor: statusColor(job),
                          }}
                        />
                      </View>
                      <View style={{ flexDirection: "row", alignItems: "center" }}>
                        <Text style={{ color: colors.faint, fontSize: 10, fontFamily: monoFont, flex: 1, numberOfLines: 1 }}>
                          {job.direction === "upload"
                            ? `${job.localPath || "内存文件"} → ${job.remotePath}`
                            : `${job.remotePath} → ${job.localPath}`}
                        </Text>
                        <Text style={{ color: colors.muted, fontSize: 10, marginLeft: 8 }}>
                          {formatSize(job.transferred)} / {job.total > 0 ? formatSize(job.total) : "?"}
                        </Text>
                      </View>
                      <If when={job.error}>
                        <Text style={{ color: job.status === "skipped" ? colors.amber : colors.danger, fontSize: 10, marginTop: 5 }}>
                          {job.error}
                        </Text>
                      </If>
                      <View style={{ flexDirection: "row", gap: 6, justifyContent: "flex-end", marginTop: 6 }}>
                        <If when={job.status === "running" || job.status === "queued"}>
                          <Button
                            testID={`transfer-pause-${job.id}`}
                            onPress={() => void pauseJob(job.id)}
                            style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
                          >
                            <Text style={{ color: colors.amber, fontSize: 10 }}>暂停</Text>
                          </Button>
                          <Button
                            testID={`transfer-cancel-${job.id}`}
                            onPress={() => void cancel(job.id)}
                            style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
                          >
                            <Text style={{ color: colors.danger, fontSize: 10 }}>取消</Text>
                          </Button>
                        </If>
                        <If when={job.status === "paused"}>
                          <Button
                            testID={`transfer-resume-${job.id}`}
                            onPress={() => void resumeJob(job.id)}
                            style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
                          >
                            <Text style={{ color: colors.accent, fontSize: 10 }}>继续</Text>
                          </Button>
                          <Button
                            testID={`transfer-cancel-${job.id}`}
                            onPress={() => void cancel(job.id)}
                            style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
                          >
                            <Text style={{ color: colors.danger, fontSize: 10 }}>取消</Text>
                          </Button>
                        </If>
                        <If when={job.status === "error" || job.status === "cancelled" || job.status === "skipped"}>
                          <Button
                            testID={`transfer-retry-${job.id}`}
                            onPress={() => void retry(job.id)}
                            style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
                          >
                            <Text style={{ color: colors.accent, fontSize: 10 }}>重试</Text>
                          </Button>
                          <Button
                            testID={`transfer-remove-${job.id}`}
                            onPress={() => void remove(job.id)}
                            style={{ ...dangerButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
                          >
                            <Text style={{ color: colors.danger, fontSize: 10 }}>移除</Text>
                          </Button>
                        </If>
                        <If when={job.status === "done"}>
                          <Button
                            testID={`transfer-remove-${job.id}`}
                            onPress={() => void remove(job.id)}
                            style={{ ...secondaryButtonStyle, height: 24, paddingLeft: 8, paddingRight: 8 }}
                          >
                            <Text style={{ color: colors.muted, fontSize: 10 }}>移除</Text>
                          </Button>
                        </If>
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </Scroll>
        </Dialog>
      </If>
    </View>
  );
}
