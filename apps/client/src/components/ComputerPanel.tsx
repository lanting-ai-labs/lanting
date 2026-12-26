import { cleanup, Scroll, signal, Text, View, WebView } from "nsh";
import { AlertDialog, Button, Input, Terminal } from "nsh/base";
import type { TerminalRef } from "nsh/base";

import {
  createComputer,
  deleteComputer,
  execComputerCommand,
  listComputers,
  listComputerFiles,
  openComputerTerminal,
  readToken,
  readComputerFile,
  writeComputerFile,
} from "../api";
import type {
  Computer,
  ComputerState,
  ComputerTerminalConnection,
  ExecResult,
  FsEntry,
} from "../api";
import { describeError } from "../format";
import { decodeBase64, encodeResizeFrame, encodeStdinFrame } from "../terminal-frames";
import { computerDesktopPageUrl, selectStreamingMode } from "../streaming";
import type { StreamingMode } from "../streaming";
import { API_BASE_URL } from "../config";

const STATE_CLASS: Record<ComputerState, string> = {
  provisioning: "border-primary/30 bg-primary/10 text-primary",
  ready: "border-primary/30 bg-primary/10 text-primary",
  idle: "border-border bg-muted text-muted-foreground",
  suspended: "border-destructive/30 bg-destructive/10 text-destructive",
  destroyed: "border-destructive/30 bg-destructive/10 text-destructive",
};

type TerminalStatus = "idle" | "connecting" | "open" | "closed";

const STATUS_LABEL: Record<TerminalStatus, string> = {
  idle: "未连接",
  connecting: "连接中…",
  open: "已连接",
  closed: "已断开",
};

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: "#d0d7de",
  borderRadius: 8,
};

function specText(computer: Computer): string {
  const parts: string[] = [];
  if (typeof computer.cpu_limit === "number") parts.push(`${computer.cpu_limit} vCPU`);
  if (typeof computer.memory_mb === "number") parts.push(`${computer.memory_mb} MB`);
  if (computer.image) parts.push(computer.image);
  return parts.length > 0 ? parts.join(" · ") : "—";
}

function expiresText(computer: Computer): string {
  return computer.expires_at ? `到期 ${computer.expires_at}` : "无到期时间";
}

function parsePositiveInt(value: string): number | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const parsed = Number.parseInt(trimmed, 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : undefined;
}

export function ComputerPanel() {
  const computers = signal<Computer[]>([]);
  const nameInput = signal("");
  const imageInput = signal("");
  const cpuInput = signal("");
  const memoryInput = signal("");
  const message = signal<string | null>(null);
  const busy = signal(false);
  const selectedId = signal<string | null>(null);
  const terminalStatus = signal<TerminalStatus>("idle");
  const terminalNotice = signal<string | null>(null);
  const filesId = signal<string | null>(null);
  const fsPath = signal(".");
  const fsEntries = signal<FsEntry[]>([]);
  const openFile = signal<string | null>(null);
  const fileContent = signal("");
  const commandInput = signal("");
  const commandResult = signal<ExecResult | null>(null);
  const opsBusy = signal(false);
  const opsMessage = signal<string | null>(null);
  const desktopUrl = signal<string | null>(null);
  const desktopMode = signal<StreamingMode>("jpeg");
  const desktopMessage = signal<string | null>(null);

  let term: TerminalRef | undefined;
  let socket: ComputerTerminalConnection | null = null;
  let decoder: TextDecoder | null = null;
  let connectSeq = 0;
  let pendingResize: { cols: number; rows: number } | null = null;

  const loadComputers = async (): Promise<void> => {
    try {
      computers.set(await listComputers());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const disconnectTerminal = (): void => {
    connectSeq += 1;
    if (socket) {
      try {
        socket.close();
      } catch {
        // Already closed.
      }
      socket = null;
    }
    decoder = null;
    pendingResize = null;
    try {
      term?.reset();
    } catch {
      // The terminal is not mounted yet.
    }
    terminalStatus.set("idle");
  };

  const closeTerminal = (): void => {
    disconnectTerminal();
    selectedId.set(null);
    terminalNotice.set(null);
  };

  const connectTerminal = async (computer: Computer): Promise<void> => {
    disconnectTerminal();
    const seq = ++connectSeq;
    selectedId.set(computer.id);
    terminalNotice.set(null);
    terminalStatus.set("connecting");
    decoder = new TextDecoder("utf-8");
    let opened = false;
    try {
      const connection = await openComputerTerminal(computer.id, {
        onOpen: () => {
          if (seq !== connectSeq) return;
          opened = true;
          terminalStatus.set("open");
          if (pendingResize) {
            socket?.send(encodeResizeFrame(pendingResize.cols, pendingResize.rows));
          }
        },
        onFrame: (frame) => {
          if (seq !== connectSeq) return;
          if (frame.type === "stdout") {
            try {
              const text = decoder
                ? decoder.decode(decodeBase64(frame.data), { stream: true })
                : "";
              if (text.length > 0) term?.write(text);
            } catch (error) {
              terminalNotice.set(describeError(error));
            }
          } else if (frame.type === "exit") {
            terminalNotice.set(
              frame.code !== undefined && frame.code !== null
                ? `进程已退出（code ${frame.code}）`
                : "进程已退出",
            );
            terminalStatus.set("closed");
          }
        },
        onClose: ({ code, reason, clean }) => {
          if (seq !== connectSeq) return;
          terminalStatus.set("closed");
          terminalNotice.set(
            clean
              ? `连接已关闭（${code}${reason ? ` ${reason}` : ""}）`
              : `连接中断（${code}）`,
          );
        },
        onError: (error) => {
          if (seq !== connectSeq) return;
          terminalStatus.set("closed");
          terminalNotice.set(describeError(error));
        },
      });
      if (seq !== connectSeq) {
        connection.close();
        return;
      }
      socket = connection;
      if (opened && pendingResize) {
        socket.send(encodeResizeFrame(pendingResize.cols, pendingResize.rows));
      }
    } catch (error) {
      if (seq !== connectSeq) return;
      terminalStatus.set("closed");
      terminalNotice.set(describeError(error));
    }
  };

  const reconnectTerminal = (): void => {
    const id = selectedId();
    const computer = computers().find((item) => item.id === id);
    if (computer) void connectTerminal(computer);
  };

  const addComputer = async (): Promise<void> => {
    const name = nameInput().trim();
    const image = imageInput().trim();
    message.set(null);
    busy.set(true);
    try {
      await createComputer({
        name: name || undefined,
        image: image || undefined,
        cpu_limit: parsePositiveInt(cpuInput()),
        memory_mb: parsePositiveInt(memoryInput()),
      });
      nameInput.set("");
      imageInput.set("");
      cpuInput.set("");
      memoryInput.set("");
      await loadComputers();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const removeComputer = async (computer: Computer): Promise<void> => {
    const result = await AlertDialog.show({
      title: "删除云电脑？",
      description: `“${computer.name}” 及其终端会话会被删除，无法恢复。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    message.set(null);
    try {
      await deleteComputer(computer.id);
      if (selectedId() === computer.id) closeTerminal();
      await loadComputers();
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const joinPath = (base: string, name: string): string => {
    if (!base || base === ".") return name;
    return `${base.replace(/\/+$/, "")}/${name}`;
  };

  const loadFiles = async (computerId: string, path: string): Promise<void> => {
    opsMessage.set(null);
    opsBusy.set(true);
    try {
      const listing = await listComputerFiles(computerId, path);
      filesId.set(computerId);
      fsPath.set(listing.path || ".");
      fsEntries.set(listing.entries);
      openFile.set(null);
      fileContent.set("");
    } catch (error) {
      opsMessage.set(describeError(error));
    } finally {
      opsBusy.set(false);
    }
  };

  const openFsEntry = async (entry: FsEntry): Promise<void> => {
    const computerId = filesId();
    if (!computerId) return;
    const path = joinPath(fsPath(), entry.name);
    if (entry.kind === "directory") {
      await loadFiles(computerId, path);
      return;
    }
    opsMessage.set(null);
    opsBusy.set(true);
    try {
      const file = await readComputerFile(computerId, path);
      openFile.set(file.path);
      fileContent.set(file.content);
    } catch (error) {
      opsMessage.set(describeError(error));
    } finally {
      opsBusy.set(false);
    }
  };

  const saveOpenFile = async (): Promise<void> => {
    const computerId = filesId();
    const path = openFile();
    if (!computerId || !path) return;
    opsMessage.set(null);
    opsBusy.set(true);
    try {
      await writeComputerFile(computerId, path, fileContent());
      opsMessage.set(`已保存 ${path}`);
    } catch (error) {
      opsMessage.set(describeError(error));
    } finally {
      opsBusy.set(false);
    }
  };

  const runCommand = async (): Promise<void> => {
    const computerId = filesId();
    const command = commandInput().trim();
    if (!computerId || !command) return;
    opsMessage.set(null);
    opsBusy.set(true);
    try {
      commandResult.set(await execComputerCommand(computerId, command, fsPath()));
    } catch (error) {
      opsMessage.set(describeError(error));
    } finally {
      opsBusy.set(false);
    }
  };

  const openDesktop = async (computer: Computer): Promise<void> => {
    desktopMessage.set(null);
    try {
      const token = await readToken();
      if (!token) throw new Error("未登录：未找到访问令牌");
      desktopMode.set(selectStreamingMode());
      desktopUrl.set(computerDesktopPageUrl(computer.id, token, API_BASE_URL));
    } catch (error) {
      desktopMessage.set(describeError(error));
    }
  };

  const selectedName = (): string => {
    const id = selectedId();
    const found = computers().find((item) => item.id === id);
    return found ? found.name : (id ?? "");
  };

  void loadComputers();

  cleanup(() => {
    connectSeq += 1;
    if (socket) {
      try {
        socket.close();
      } catch {
        // Already closed.
      }
      socket = null;
    }
    decoder = null;
  });

  return (
    <View testID="computer-panel" style={{ flex: 1 }}>
      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
        <If when={message()}>
          {(text) => (
            <View
              testID="computer-error"
              class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-2 py-1.5"
            >
              <Text class="text-xs text-destructive">{text()}</Text>
            </View>
          )}
        </If>

        <View class="gap-2 rounded-(--radius) border border-border p-3">
          <Text class="text-sm font-medium text-foreground">新建云电脑</Text>
          <Input
            testID="computer-name-input"
            value={nameInput()}
            onChange={({ value }) => nameInput.set(value)}
            placeholder="名称（可选）"
            style={fieldStyle}
          />
          <Input
            testID="computer-image-input"
            value={imageInput()}
            onChange={({ value }) => imageInput.set(value)}
            placeholder="镜像（可选，如 ubuntu-24.04）"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
          <View class="flex-row items-center gap-2">
            <Input
              testID="computer-cpu-input"
              value={cpuInput()}
              onChange={({ value }) => cpuInput.set(value)}
              placeholder="vCPU（可选）"
              keyboardType="numeric"
              style={{ flex: 1, ...fieldStyle }}
            />
            <Input
              testID="computer-memory-input"
              value={memoryInput()}
              onChange={({ value }) => memoryInput.set(value)}
              placeholder="内存 MB（可选）"
              keyboardType="numeric"
              style={{ flex: 1, ...fieldStyle }}
            />
          </View>
          <Button
            testID="computer-create"
            onPress={() => {
              void addComputer();
            }}
            disabled={busy()}
            class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">创建</Text>
          </Button>
        </View>

        <View class="gap-2 rounded-(--radius) border border-border p-3">
          <Text class="text-sm font-medium text-foreground">云电脑</Text>
          <If
            when={computers().length === 0}
            else={
              <View class="gap-2">
                <Each of={computers()} key={(computer) => computer.id}>
                  {(computer) => (
                    <View
                      testID={`computer-row-${computer().id}`}
                      class="gap-1 rounded-(--radius) border border-border p-2"
                    >
                      <View class="flex-row items-center gap-2">
                        <Text
                          class="flex-1 text-sm text-foreground"
                          style={{ numberOfLines: 1 }}
                        >
                          {computer().name}
                        </Text>
                        <View
                          testID={`computer-status-${computer().id}`}
                          class={`rounded-(--radius) border px-1.5 py-0.5 ${STATE_CLASS[computer().state]}`}
                        >
                          <Text class="text-xs">{computer().state}</Text>
                        </View>
                      </View>
                      <Text class="text-xs text-muted-foreground">
                        {specText(computer())}
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {expiresText(computer())}
                      </Text>
                      <View class="flex-row items-center gap-1">
                        <Button
                          testID={`computer-terminal-${computer().id}`}
                          onPress={() => {
                            void connectTerminal(computer());
                          }}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">终端</Text>
                        </Button>
                        <Button
                          testID={`computer-files-${computer().id}`}
                          onPress={() => {
                            void loadFiles(computer().id, ".");
                          }}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">文件</Text>
                        </Button>
                        <Button
                          testID={`computer-desktop-${computer().id}`}
                          onPress={() => {
                            void openDesktop(computer());
                          }}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">桌面</Text>
                        </Button>
                        <Button
                          testID={`computer-delete-${computer().id}`}
                          onPress={() => {
                            void removeComputer(computer());
                          }}
                          class="rounded-(--radius) px-2 py-1 active:bg-muted"
                        >
                          <Text class="text-xs text-destructive">删除</Text>
                        </Button>
                      </View>
                    </View>
                  )}
                </Each>
              </View>
            }
          >
            <Text class="text-sm text-muted-foreground">暂无云电脑</Text>
          </If>
        </View>

        <If when={filesId()}>
          <View
            testID="computer-workspace-panel"
            class="gap-2 rounded-(--radius) border border-border p-3"
          >
            <View class="flex-row items-center gap-2">
              <Text
                class="flex-1 text-sm font-medium text-foreground"
                style={{ numberOfLines: 1 }}
              >
                文件 · {fsPath()}
              </Text>
              <Button
                testID="computer-files-refresh"
                onPress={() => {
                  const id = filesId();
                  if (id) void loadFiles(id, fsPath());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">刷新</Text>
              </Button>
              <Button
                testID="computer-files-close"
                onPress={() => {
                  filesId.set(null);
                  openFile.set(null);
                  commandResult.set(null);
                  opsMessage.set(null);
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">关闭</Text>
              </Button>
            </View>

            <If when={opsMessage()}>
              {(text) => (
                <Text testID="computer-ops-message" class="text-xs text-muted-foreground">
                  {text()}
                </Text>
              )}
            </If>

            <If when={fsEntries().length > 0}>
              <View class="gap-1">
                <Each of={fsEntries()} key={(entry) => entry.name}>
                  {(entry) => (
                    <Button
                      testID={`computer-fs-entry-${entry().name}`}
                      onPress={() => {
                        void openFsEntry(entry());
                      }}
                      disabled={opsBusy()}
                      class="flex-row items-center justify-between rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                        {entry().kind === "directory" ? "▸ " : "  "}
                        {entry().name}
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {entry().kind === "directory" ? "dir" : `${entry().size} B`}
                      </Text>
                    </Button>
                  )}
                </Each>
              </View>
            </If>

            <If when={openFile()}>
              {(path) => (
                <View class="gap-1 border-t border-border pt-2">
                  <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
                    {path()}
                  </Text>
                  <Input
                    testID="computer-file-content"
                    value={fileContent()}
                    onChange={({ value }) => fileContent.set(value)}
                    style={fieldStyle}
                  />
                  <Button
                    testID="computer-file-save"
                    onPress={() => {
                      void saveOpenFile();
                    }}
                    disabled={opsBusy()}
                    class="items-center rounded-(--radius) bg-primary px-2 py-1.5 active:bg-primary/90 disabled:opacity-50"
                  >
                    <Text class="text-xs text-primary-foreground">保存文件</Text>
                  </Button>
                </View>
              )}
            </If>

            <View class="gap-1 border-t border-border pt-2">
              <Text class="text-xs font-medium text-foreground">命令</Text>
              <View class="flex-row items-center gap-1">
                <Input
                  testID="computer-command-input"
                  value={commandInput()}
                  onChange={({ value }) => commandInput.set(value)}
                  placeholder="在当前目录运行命令"
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={{ flex: 1, ...fieldStyle }}
                />
                <Button
                  testID="computer-command-run"
                  onPress={() => {
                    void runCommand();
                  }}
                  disabled={opsBusy() || commandInput().trim().length === 0}
                  class="rounded-(--radius) bg-primary px-2 py-2 active:bg-primary/90 disabled:opacity-50"
                >
                  <Text class="text-xs text-primary-foreground">运行</Text>
                </Button>
              </View>
              <If when={commandResult()}>
                {(result) => (
                  <Scroll style={{ maxHeight: 160 }} contentStyle={{ padding: 8 }}>
                    <Text testID="computer-command-output" class="text-xs text-foreground">
                      {`exit ${result().exit_code ?? "?"}\n${result().stdout}${result().stderr ? `\n${result().stderr}` : ""}`}
                    </Text>
                  </Scroll>
                )}
              </If>
            </View>
          </View>
        </If>

        <If when={selectedId()}>
          <View
            testID="computer-terminal-panel"
            class="gap-2 rounded-(--radius) border border-border p-3"
          >
            <View class="flex-row items-center justify-between gap-2">
              <Text
                class="flex-1 text-sm font-medium text-foreground"
                style={{ numberOfLines: 1 }}
              >
                终端 · {selectedName()}
              </Text>
              <Text testID="computer-terminal-status" class="text-xs text-muted-foreground">
                {STATUS_LABEL[terminalStatus()]}
              </Text>
              <Button
                testID="computer-terminal-close"
                onPress={closeTerminal}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">关闭</Text>
              </Button>
            </View>

            <View style={{ height: 220 }} class="rounded-(--radius) bg-black/90 p-1">
              <Terminal
                ref={(ref) => {
                  term = ref;
                }}
                accessibilityLabel="云电脑终端"
                onData={({ data }) => {
                  if (socket) socket.send(encodeStdinFrame(data));
                }}
                onResize={({ cols, rows }) => {
                  pendingResize = { cols, rows };
                  if (socket) socket.send(encodeResizeFrame(cols, rows));
                }}
                class="flex-1"
              />
            </View>

            <If when={terminalNotice()}>
              {(notice) => (
                <Text testID="computer-terminal-notice" class="text-xs text-muted-foreground">
                  {notice()}
                </Text>
              )}
            </If>

            <If when={terminalStatus() === "closed"}>
              <View
                testID="computer-terminal-closed"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-destructive/30 bg-destructive/10 px-2 py-1.5"
              >
                <Text class="flex-1 text-xs text-destructive">
                  连接已断开，可以重新连接这台云电脑的终端。
                </Text>
                <Button
                  testID="computer-terminal-reconnect"
                  onPress={reconnectTerminal}
                  class="rounded-(--radius) bg-primary px-2 py-1 active:bg-primary/90"
                >
                  <Text class="text-xs text-primary-foreground">重连</Text>
                </Button>
              </View>
            </If>
          </View>
        </If>

        <If when={desktopUrl()}>
          {(url) => (
            <View
              testID="computer-desktop-panel"
              class="gap-2 rounded-(--radius) border border-border p-3"
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text class="flex-1 text-sm font-medium text-foreground">
                  桌面串流 · {desktopMode()}
                </Text>
                <Button
                  testID="computer-desktop-close"
                  onPress={() => {
                    desktopUrl.set(null);
                    desktopMessage.set(null);
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">关闭</Text>
                </Button>
              </View>
              <If when={desktopMessage()}>
                {(text) => (
                  <Text testID="computer-desktop-error" class="text-xs text-destructive">
                    {text()}
                  </Text>
                )}
              </If>
              <View style={{ height: 320 }} class="overflow-hidden rounded-(--radius) bg-black">
                <WebView
                  testID="computer-desktop-webview"
                  src={url()}
                  incognito
                  allowNavigation={["api.lanting.example"]}
                  onError={(event) => desktopMessage.set(event.message)}
                  style={{ flex: 1 }}
                />
              </View>
            </View>
          )}
        </If>

        <Text class="text-xs text-muted-foreground">
          终端通过 GET /computers/&#123;id&#125;/terminal 的 WebSocket 与 computerd
          透传 JSON 帧（stdin / stdout / resize / exit），字节字段为 base64。
        </Text>
      </Scroll>
    </View>
  );
}
