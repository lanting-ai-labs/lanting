import { cleanup, Image, Scroll, signal, Text, token, View, WebView } from "nsh";
import { AlertDialog, Button, Checkbox, Editor, Input, Terminal } from "nsh/base";
import type { TerminalRef } from "nsh/base";

import {
  createComputer,
  createEnvironmentProfile,
  controlComputerBrowser,
  deleteComputer,
  deleteEnvironmentProfile,
  deleteEnvironmentSecret,
  execComputerCommand,
  listComputers,
  listEnvironmentProfiles,
  listEnvironmentSecrets,
  listComputerFiles,
  openComputerTerminal,
  readToken,
  readComputerFile,
  updateEnvironmentProfile,
  upsertEnvironmentSecret,
  writeComputerFile,
} from "../api";
import type {
  Computer,
  ComputerBrowserResult,
  ComputerState,
  ComputerTerminalConnection,
  EnvironmentProfile,
  EnvironmentSecret,
  ExecResult,
  FsEntry,
} from "../api";
import { describeError } from "../format";
import { decodeBase64, encodeResizeFrame, encodeStdinFrame } from "../terminal-frames";
import { computerDesktopPageUrl, selectStreamingMode } from "../streaming";
import type { StreamingMode } from "../streaming";
import { apiBaseUrl } from "../config";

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
  borderColor: token("input"),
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

function formatEnvironmentVariables(values: Record<string, string> = {}): string {
  return Object.entries(values)
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([key, value]) => `${key}=${value}`)
    .join("\n");
}

function parseEnvironmentVariables(raw: string): Record<string, string> {
  const result: Record<string, string> = {};
  const reservedMarkers = [
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "CREDENTIAL",
    "PRIVATE_KEY",
    "API_KEY",
    "ACCESS_KEY",
    "AUTHORIZATION",
    "COOKIE",
    "SESSION",
  ];
  for (const [index, line] of raw.split("\n").entries()) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const separator = trimmed.indexOf("=");
    if (separator <= 0) {
      throw new Error(`第 ${index + 1} 行应为 KEY=VALUE`);
    }
    const key = trimmed.slice(0, separator).trim();
    const value = trimmed.slice(separator + 1);
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key) || key.length > 128) {
      throw new Error(`环境变量名 ${key || "(空)"} 不合法`);
    }
    const upper = key.toUpperCase();
    if (
      upper.startsWith("LANTING_") ||
      ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "LD_PRELOAD", "LD_LIBRARY_PATH", "BASH_ENV", "ENV"].includes(upper) ||
      reservedMarkers.some((marker) => upper.includes(marker))
    ) {
      throw new Error("环境变量不能使用保留名称或保存密钥");
    }
    if (Object.prototype.hasOwnProperty.call(result, key)) {
      throw new Error(`环境变量 ${key} 重复`);
    }
    if (value.length > 4096 || value.includes("\0")) {
      throw new Error(`环境变量 ${key} 的值过长或包含非法字符`);
    }
    result[key] = value;
  }
  if (Object.keys(result).length > 64) {
    throw new Error("环境变量最多 64 项");
  }
  return result;
}

function parseRequiredSecrets(raw: string): string[] {
  const names = raw
    .split(/[\s,]+/)
    .map((value) => value.trim().toUpperCase())
    .filter(Boolean);
  if (names.length > 32) {
    throw new Error("环境最多声明 32 个必需密钥");
  }
  const unique: string[] = [];
  for (const name of names) {
    if (!/^[A-Z_][A-Z0-9_]*$/.test(name) || name.length > 128) {
      throw new Error(`密钥名 ${name} 不合法`);
    }
    if (
      name.startsWith("LANTING_") ||
      ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "LD_PRELOAD", "LD_LIBRARY_PATH", "BASH_ENV", "ENV"].includes(name)
    ) {
      throw new Error(`密钥名 ${name} 是保留名称`);
    }
    if (!unique.includes(name)) unique.push(name);
  }
  return unique.sort();
}

function parseAllowedHosts(raw: string): string[] {
  const hosts = raw
    .split(/[\s,]+/)
    .map((value) => value.trim().toLowerCase().replace(/\.$/, ""))
    .filter(Boolean);
  if (hosts.length > 64) {
    throw new Error("出站白名单最多 64 项");
  }
  const unique: string[] = [];
  for (const host of hosts) {
    const domain = host.replace(/^(\*\.|\.)/, "");
    const valid =
      domain.length > 0 &&
      domain.length <= 253 &&
      domain !== "localhost" &&
      !domain.endsWith(".localhost") &&
      !/^\d{1,3}(\.\d{1,3}){3}$/.test(domain) &&
      !domain.includes(":") &&
      domain.split(".").every(
        (label) =>
          label.length > 0 &&
          label.length <= 63 &&
          /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label),
      );
    if (!valid) {
      throw new Error(`出站域名 ${host} 不合法`);
    }
    if (!unique.includes(host)) unique.push(host);
  }
  return unique.sort();
}

export function ComputerPanel() {
  const computers = signal<Computer[]>([]);
  const nameInput = signal("");
  const imageInput = signal("");
  const cpuInput = signal("");
  const memoryInput = signal("");
  const environments = signal<EnvironmentProfile[]>([]);
  const environmentId = signal<string | null>(null);
  const environmentEditingId = signal<string | null>(null);
  const environmentName = signal("");
  const environmentDescription = signal("");
  const environmentImage = signal("");
  const environmentCpu = signal("");
  const environmentMemory = signal("");
  const environmentInstallScript = signal("");
  const environmentStartScript = signal("");
  const environmentVariables = signal("");
  const environmentRequiredSecrets = signal("");
  const environmentNetworkSecrets = signal("");
  const environmentVpnSecret = signal("");
  const environmentAllowedHosts = signal("");
  const environmentVisibility = signal<"private" | "space">("private");
  const environmentPublished = signal(false);
  const environmentMessage = signal<string | null>(null);
  const environmentBusy = signal(false);
  const environmentSecrets = signal<EnvironmentSecret[]>([]);
  const secretName = signal("");
  const secretValue = signal("");
  const secretMessage = signal<string | null>(null);
  const secretBusy = signal(false);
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
  const browserId = signal<string | null>(null);
  const browserUrlInput = signal("");
  const browserRefInput = signal("");
  const browserTextInput = signal("");
  const browserKeyInput = signal("Enter");
  const browserResult = signal<ComputerBrowserResult | null>(null);
  const browserMessage = signal<string | null>(null);
  const browserBusy = signal(false);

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

  const loadEnvironments = async (): Promise<void> => {
    try {
      const profiles = await listEnvironmentProfiles();
      environments.set(profiles);
      if (environmentId() && !profiles.some((profile) => profile.id === environmentId())) {
        environmentId.set(null);
      }
    } catch (error) {
      environmentMessage.set(describeError(error));
    }
  };

  const loadEnvironmentSecrets = async (): Promise<void> => {
    try {
      environmentSecrets.set(await listEnvironmentSecrets());
    } catch (error) {
      secretMessage.set(describeError(error));
    }
  };

  const resetEnvironmentForm = (): void => {
    environmentEditingId.set(null);
    environmentName.set("");
    environmentDescription.set("");
    environmentImage.set("");
    environmentCpu.set("");
    environmentMemory.set("");
    environmentInstallScript.set("");
    environmentStartScript.set("");
    environmentVariables.set("");
    environmentRequiredSecrets.set("");
    environmentNetworkSecrets.set("");
    environmentVpnSecret.set("");
    environmentAllowedHosts.set("");
    environmentVisibility.set("private");
    environmentPublished.set(false);
  };

  const editEnvironment = (profile: EnvironmentProfile): void => {
    environmentEditingId.set(profile.id);
    environmentName.set(profile.name);
    environmentDescription.set(profile.description);
    environmentImage.set(profile.image);
    environmentCpu.set(String(profile.cpu_limit));
    environmentMemory.set(String(profile.memory_mb));
    environmentInstallScript.set(profile.install_script);
    environmentStartScript.set(profile.start_script);
    environmentVariables.set(formatEnvironmentVariables(profile.env_vars));
    environmentRequiredSecrets.set((profile.required_secrets ?? []).join(", "));
    environmentNetworkSecrets.set((profile.network_secrets ?? []).join(", "));
    environmentVpnSecret.set(profile.vpn_secret ?? "");
    environmentAllowedHosts.set((profile.allowed_hosts ?? []).join(", "));
    environmentVisibility.set(profile.visibility);
    environmentPublished.set(profile.published);
    environmentMessage.set(null);
  };

  const saveEnvironment = async (): Promise<void> => {
    const name = environmentName().trim();
    if (!name) {
      environmentMessage.set("请填写环境名称");
      return;
    }
    let envVars: Record<string, string>;
    try {
      envVars = parseEnvironmentVariables(environmentVariables());
    } catch (error) {
      environmentMessage.set(error instanceof Error ? error.message : "环境变量格式不正确");
      return;
    }
    let requiredSecrets: string[];
    try {
      requiredSecrets = parseRequiredSecrets(environmentRequiredSecrets());
      if (
        requiredSecrets.some((secret) =>
          Object.keys(envVars).some((key) => key.toUpperCase() === secret),
        )
      ) {
        throw new Error("同一名称不能同时作为普通环境变量和必需密钥");
      }
    } catch (error) {
      environmentMessage.set(error instanceof Error ? error.message : "必需密钥格式不正确");
      return;
    }
    let networkSecrets: string[];
    try {
      networkSecrets = parseRequiredSecrets(environmentNetworkSecrets());
      if (networkSecrets.some((secret) => !requiredSecrets.includes(secret))) {
        throw new Error("代理代换密钥必须同时列入必需密钥");
      }
    } catch (error) {
      environmentMessage.set(
        error instanceof Error ? error.message : "代理代换密钥格式不正确",
      );
      return;
    }
    let vpnSecret: string | null = null;
    try {
      const parsed = parseRequiredSecrets(environmentVpnSecret());
      if (parsed.length > 1) {
        throw new Error("VPN 密钥只能填写一个名称");
      }
      vpnSecret = parsed[0] ?? null;
      if (
        vpnSecret &&
        (!requiredSecrets.includes(vpnSecret) || networkSecrets.includes(vpnSecret))
      ) {
        throw new Error("VPN 密钥必须列入必需密钥，且不能同时作为代理代换密钥");
      }
    } catch (error) {
      environmentMessage.set(error instanceof Error ? error.message : "VPN 密钥格式不正确");
      return;
    }
    let allowedHosts: string[];
    try {
      allowedHosts = parseAllowedHosts(environmentAllowedHosts());
    } catch (error) {
      environmentMessage.set(error instanceof Error ? error.message : "出站白名单格式不正确");
      return;
    }
    const input = {
      name,
      description: environmentDescription().trim(),
      image: environmentImage().trim() || undefined,
      cpu_limit: parsePositiveInt(environmentCpu()),
      memory_mb: parsePositiveInt(environmentMemory()),
      install_script: environmentInstallScript().trim(),
      start_script: environmentStartScript().trim(),
      env_vars: envVars,
      required_secrets: requiredSecrets,
      network_secrets: networkSecrets,
      vpn_secret: vpnSecret ?? "",
      allowed_hosts: allowedHosts,
      visibility: environmentVisibility(),
      published: environmentPublished(),
    };
    environmentMessage.set(null);
    environmentBusy.set(true);
    try {
      const editingId = environmentEditingId();
      if (editingId) {
        await updateEnvironmentProfile(editingId, input);
      } else {
        await createEnvironmentProfile(input);
      }
      resetEnvironmentForm();
      await loadEnvironments();
      environmentMessage.set(editingId ? "环境已更新" : "环境已创建");
    } catch (error) {
      environmentMessage.set(describeError(error));
    } finally {
      environmentBusy.set(false);
    }
  };

  const toggleEnvironmentPublished = async (profile: EnvironmentProfile): Promise<void> => {
    environmentMessage.set(null);
    environmentBusy.set(true);
    try {
      await updateEnvironmentProfile(profile.id, {
        name: profile.name,
        description: profile.description,
        image: profile.image,
        cpu_limit: profile.cpu_limit,
        memory_mb: profile.memory_mb,
        install_script: profile.install_script,
        start_script: profile.start_script,
        visibility: profile.published ? profile.visibility : "space",
        published: !profile.published,
      });
      await loadEnvironments();
    } catch (error) {
      environmentMessage.set(describeError(error));
    } finally {
      environmentBusy.set(false);
    }
  };

  const removeEnvironment = async (profile: EnvironmentProfile): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除环境？",
      description: `“${profile.name}” 删除后无法恢复，已创建的云电脑不受影响。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    environmentMessage.set(null);
    environmentBusy.set(true);
    try {
      await deleteEnvironmentProfile(profile.id);
      if (environmentId() === profile.id) environmentId.set(null);
      if (environmentEditingId() === profile.id) resetEnvironmentForm();
      await loadEnvironments();
    } catch (error) {
      environmentMessage.set(describeError(error));
    } finally {
      environmentBusy.set(false);
    }
  };

  const saveEnvironmentSecret = async (): Promise<void> => {
    const name = secretName().trim().toUpperCase();
    const value = secretValue();
    if (!name || !value) {
      secretMessage.set("请填写密钥名称和值");
      return;
    }
    secretMessage.set(null);
    secretBusy.set(true);
    try {
      await upsertEnvironmentSecret(name, value);
      secretName.set("");
      secretValue.set("");
      await loadEnvironmentSecrets();
      secretMessage.set("密钥已加密保存");
    } catch (error) {
      secretMessage.set(describeError(error));
    } finally {
      secretBusy.set(false);
    }
  };

  const removeEnvironmentSecret = async (secret: EnvironmentSecret): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除个人密钥？",
      description: `“${secret.name}” 删除后，需要它的环境将无法创建云电脑。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    secretMessage.set(null);
    secretBusy.set(true);
    try {
      await deleteEnvironmentSecret(secret.name);
      await loadEnvironmentSecrets();
    } catch (error) {
      secretMessage.set(describeError(error));
    } finally {
      secretBusy.set(false);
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
        environment_id: environmentId() ?? undefined,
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
      closeOnBackdropPress: true,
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
      desktopUrl.set(computerDesktopPageUrl(computer.id, token, apiBaseUrl()));
    } catch (error) {
      desktopMessage.set(describeError(error));
    }
  };

  const openBrowser = (computer: Computer): void => {
    browserId.set(computer.id);
    browserUrlInput.set("");
    browserRefInput.set("");
    browserTextInput.set("");
    browserKeyInput.set("Enter");
    browserResult.set(null);
    browserMessage.set(null);
  };

  const runBrowserAction = async (
    action:
      | "open"
      | "snapshot"
      | "click"
      | "type"
      | "key"
      | "scroll"
      | "back"
      | "forward"
      | "screenshot",
    fields: {
      url?: string;
      ref?: string;
      text?: string;
      key?: string;
      amount?: number;
      full_page?: boolean;
    } = {},
  ): Promise<void> => {
    const computerId = browserId();
    if (!computerId) return;
    browserMessage.set(null);
    browserBusy.set(true);
    try {
      const result = await controlComputerBrowser(computerId, {
        action,
        ...fields,
      });
      browserResult.set(result);
      if (result.url) browserUrlInput.set(result.url);
    } catch (error) {
      browserMessage.set(describeError(error));
    } finally {
      browserBusy.set(false);
    }
  };

  const browserName = (): string => {
    const id = browserId();
    return computers().find((item) => item.id === id)?.name ?? id ?? "";
  };

  const selectedName = (): string => {
    const id = selectedId();
    const found = computers().find((item) => item.id === id);
    return found ? found.name : (id ?? "");
  };

  void loadComputers();
  void loadEnvironments();
  void loadEnvironmentSecrets();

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
      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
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
          <Text class="text-xs text-muted-foreground">环境</Text>
          <View class="flex-row flex-wrap gap-1">
            <Button
              testID="computer-environment-none"
              onPress={() => environmentId.set(null)}
              class={
                environmentId() === null
                  ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                  : "rounded-(--radius) px-2 py-1 active:bg-muted"
              }
            >
              <Text class="text-xs text-foreground">不使用</Text>
            </Button>
            <Each of={environments()} key={(profile) => profile.id}>
              {(profile) => (
                <Button
                  testID={`computer-environment-${profile().id}`}
                  onPress={() => environmentId.set(profile().id)}
                  class={
                    environmentId() === profile().id
                      ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                      : "rounded-(--radius) px-2 py-1 active:bg-muted"
                  }
                >
                  <Text class="text-xs text-foreground">{profile().name}</Text>
                </Button>
              )}
            </Each>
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
          <Text class="text-sm font-medium text-foreground">环境</Text>
          <Input
            testID="environment-name-input"
            value={environmentName()}
            onChange={({ value }) => environmentName.set(value)}
            placeholder="环境名称"
            style={fieldStyle}
          />
          <Input
            testID="environment-description-input"
            value={environmentDescription()}
            onChange={({ value }) => environmentDescription.set(value)}
            placeholder="描述（可选）"
            style={fieldStyle}
          />
          <Input
            testID="environment-image-input"
            value={environmentImage()}
            onChange={({ value }) => environmentImage.set(value)}
            placeholder="镜像（可选）"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
          <View class="flex-row items-center gap-2">
            <Input
              testID="environment-cpu-input"
              value={environmentCpu()}
              onChange={({ value }) => environmentCpu.set(value)}
              placeholder="vCPU"
              keyboardType="numeric"
              style={{ flex: 1, ...fieldStyle }}
            />
            <Input
              testID="environment-memory-input"
              value={environmentMemory()}
              onChange={({ value }) => environmentMemory.set(value)}
              placeholder="内存 MB"
              keyboardType="numeric"
              style={{ flex: 1, ...fieldStyle }}
            />
          </View>
          <View class="flex-row items-center gap-1">
            <Button
              testID="environment-visibility-private"
              onPress={() => {
                environmentVisibility.set("private");
                environmentPublished.set(false);
              }}
              class={
                environmentVisibility() === "private"
                  ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                  : "rounded-(--radius) px-2 py-1 active:bg-muted"
              }
            >
              <Text class="text-xs text-foreground">私有</Text>
            </Button>
            <Button
              testID="environment-visibility-space"
              onPress={() => environmentVisibility.set("space")}
              class={
                environmentVisibility() === "space"
                  ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                  : "rounded-(--radius) px-2 py-1 active:bg-muted"
              }
            >
              <Text class="text-xs text-foreground">空间共享</Text>
            </Button>
            <Checkbox
              testID="environment-published"
              checked={environmentPublished()}
              onChange={({ checked }) => {
                environmentPublished.set(checked);
                if (checked) environmentVisibility.set("space");
              }}
              class="ml-2 flex-row items-center gap-1"
              indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
              indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
            >
              <Text class="text-xs text-foreground">发布</Text>
            </Checkbox>
          </View>
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">安装脚本</Text>
            <View class="rounded-(--radius) border border-input" style={{ height: 90 }}>
              <Editor
                testID="environment-install-script"
                value={environmentInstallScript()}
                onChange={({ value }) => environmentInstallScript.set(value)}
                language="shell"
                lineNumbers={false}
                softWrap
                placeholder="# setup dependencies"
                style={{ flex: 1 }}
              />
            </View>
          </View>
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">启动脚本</Text>
            <View class="rounded-(--radius) border border-input" style={{ height: 75 }}>
              <Editor
                testID="environment-start-script"
                value={environmentStartScript()}
                onChange={({ value }) => environmentStartScript.set(value)}
                language="shell"
                lineNumbers={false}
                softWrap
                placeholder="# start services"
                style={{ flex: 1 }}
              />
            </View>
          </View>
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">环境变量（非敏感，每行 KEY=VALUE）</Text>
            <View class="rounded-(--radius) border border-input" style={{ height: 80 }}>
              <Editor
                testID="environment-variables"
                value={environmentVariables()}
                onChange={({ value }) => environmentVariables.set(value)}
                language="shell"
                lineNumbers={false}
                softWrap
                placeholder="RUST_LOG=debug"
                style={{ flex: 1 }}
              />
            </View>
          </View>
          <Input
            testID="environment-required-secrets"
            value={environmentRequiredSecrets()}
            onChange={({ value }) => environmentRequiredSecrets.set(value)}
            placeholder="必需密钥（逗号或空格分隔，如 API_KEY）"
            autoCapitalize="characters"
            autoCorrect={false}
            style={fieldStyle}
          />
          <Input
            testID="environment-network-secrets"
            value={environmentNetworkSecrets()}
            onChange={({ value }) => environmentNetworkSecrets.set(value)}
            placeholder="代理代换密钥（必需密钥子集，如 API_KEY）"
            autoCapitalize="characters"
            autoCorrect={false}
            style={fieldStyle}
          />
          <Input
            testID="environment-vpn-secret"
            value={environmentVpnSecret()}
            onChange={({ value }) => environmentVpnSecret.set(value)}
            placeholder="VPN WireGuard 密钥名（必需密钥之一，可留空）"
            autoCapitalize="characters"
            autoCorrect={false}
            style={fieldStyle}
          />
          <Input
            testID="environment-allowed-hosts"
            value={environmentAllowedHosts()}
            onChange={({ value }) => environmentAllowedHosts.set(value)}
            placeholder="出站白名单（逗号分隔，如 .github.com, api.openai.com）"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
          <View class="flex-row gap-2">
            <Button
              testID="environment-save"
              disabled={environmentBusy()}
              onPress={() => {
                void saveEnvironment();
              }}
              class="flex-1 items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {environmentEditingId() ? "更新环境" : "创建环境"}
              </Text>
            </Button>
            <If when={environmentEditingId()}>
              <Button
                testID="environment-cancel-edit"
                onPress={resetEnvironmentForm}
                class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
              >
                <Text class="text-sm text-foreground">取消</Text>
              </Button>
            </If>
          </View>
          <If when={environmentMessage()}>
            {(text) => (
              <Text testID="environment-message" class="text-xs text-muted-foreground">
                {text()}
              </Text>
            )}
          </If>
          <Each of={environments()} key={(profile) => profile.id}>
            {(profile) => (
              <View
                testID={`environment-row-${profile().id}`}
                class="flex-row items-center gap-2 rounded-(--radius) bg-muted/40 p-2"
              >
                <View class="flex-1">
                  <Text class="text-xs text-foreground">{profile().name}</Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {profile().visibility} · {profile().published ? "已发布" : "草稿"}
                    {profile().required_secrets?.length
                      ? ` · 需要 ${profile().required_secrets?.join(", ")}`
                      : ""}
                    {profile().network_secrets?.length
                      ? ` · 代理 ${profile().network_secrets?.join(", ")}`
                      : ""}
                    {profile().vpn_secret ? ` · VPN ${profile().vpn_secret}` : ""}
                    {profile().allowed_hosts?.length
                      ? ` · 出站 ${profile().allowed_hosts?.length} 项`
                      : ""}
                  </Text>
                </View>
                <If when={profile().can_edit}>
                  <Button
                    testID={`environment-edit-${profile().id}`}
                    onPress={() => editEnvironment(profile())}
                    class="rounded-(--radius) px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-primary">编辑</Text>
                  </Button>
                  <Button
                    testID={`environment-toggle-${profile().id}`}
                    disabled={environmentBusy()}
                    onPress={() => {
                      void toggleEnvironmentPublished(profile());
                    }}
                    class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-primary">
                      {profile().published ? "取消发布" : "发布"}
                    </Text>
                  </Button>
                  <Button
                    testID={`environment-delete-${profile().id}`}
                    disabled={environmentBusy()}
                    onPress={() => {
                      void removeEnvironment(profile());
                    }}
                    class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-destructive">删除</Text>
                  </Button>
                </If>
              </View>
            )}
          </Each>
          <View class="gap-2 border-t border-border pt-3">
            <Text class="text-xs font-medium text-foreground">个人密钥库</Text>
            <Text class="text-[11px] text-muted-foreground">
              仅本人可用，保存后不回显；共享环境只保存密钥名称
            </Text>
            <Input
              testID="environment-secret-name"
              value={secretName()}
              onChange={({ value }) => secretName.set(value)}
              placeholder="密钥名称，如 API_KEY"
              autoCapitalize="characters"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="environment-secret-value"
              value={secretValue()}
              onChange={({ value }) => secretValue.set(value)}
              placeholder="密钥值"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Button
              testID="environment-secret-save"
              disabled={secretBusy()}
              onPress={() => {
                void saveEnvironmentSecret();
              }}
              class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-xs text-foreground">保存密钥</Text>
            </Button>
            <If when={secretMessage()}>
              {(text) => (
                <Text testID="environment-secret-message" class="text-xs text-muted-foreground">
                  {text()}
                </Text>
              )}
            </If>
            <Each of={environmentSecrets()} key={(secret) => secret.id}>
              {(secret) => (
                <View
                  testID={`environment-secret-row-${secret().name}`}
                  class="flex-row items-center gap-2 rounded-(--radius) bg-muted/40 p-2"
                >
                  <Text class="flex-1 text-xs text-foreground">{secret().name}</Text>
                  <Button
                    testID={`environment-secret-delete-${secret().name}`}
                    disabled={secretBusy()}
                    onPress={() => {
                      void removeEnvironmentSecret(secret());
                    }}
                    class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-destructive">删除</Text>
                  </Button>
                </View>
              )}
            </Each>
          </View>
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
                          <Text class="text-xs text-primary">控制</Text>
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
                          testID={`computer-browser-${computer().id}`}
                          onPress={() => openBrowser(computer())}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">浏览器</Text>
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
                电脑控制 · {fsPath()}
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

        <If when={browserId()}>
          <View
            testID="computer-browser-panel"
            class="gap-2 rounded-(--radius) border border-border p-3"
          >
            <View class="flex-row items-center justify-between gap-2">
              <Text
                class="flex-1 text-sm font-medium text-foreground"
                style={{ numberOfLines: 1 }}
              >
                浏览器控制 · {browserName()}
              </Text>
              <Button
                testID="computer-browser-close"
                onPress={() => {
                  browserId.set(null);
                  browserResult.set(null);
                  browserMessage.set(null);
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">关闭</Text>
              </Button>
            </View>

            <If when={browserMessage()}>
              {(text) => (
                <Text testID="computer-browser-error" class="text-xs text-destructive">
                  {text()}
                </Text>
              )}
            </If>

            <View class="flex-row items-center gap-1">
              <Input
                testID="computer-browser-url"
                value={browserUrlInput()}
                onChange={({ value }) => browserUrlInput.set(value)}
                placeholder="https://example.com"
                autoCapitalize="none"
                autoCorrect={false}
                style={{ flex: 1, ...fieldStyle }}
              />
              <Button
                testID="computer-browser-open"
                disabled={browserBusy() || browserUrlInput().trim().length === 0}
                onPress={() => {
                  void runBrowserAction("open", { url: browserUrlInput().trim() });
                }}
                class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-xs text-primary-foreground">打开</Text>
              </Button>
            </View>

            <View class="flex-row flex-wrap items-center gap-1">
              <Button
                testID="computer-browser-back"
                disabled={browserBusy()}
                onPress={() => {
                  void runBrowserAction("back");
                }}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-xs text-foreground">后退</Text>
              </Button>
              <Button
                testID="computer-browser-forward"
                disabled={browserBusy()}
                onPress={() => {
                  void runBrowserAction("forward");
                }}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-xs text-foreground">前进</Text>
              </Button>
              <Button
                testID="computer-browser-snapshot"
                disabled={browserBusy()}
                onPress={() => {
                  void runBrowserAction("snapshot");
                }}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-xs text-foreground">刷新快照</Text>
              </Button>
              <Button
                testID="computer-browser-screenshot"
                disabled={browserBusy()}
                onPress={() => {
                  void runBrowserAction("screenshot", { full_page: true });
                }}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-xs text-foreground">整页截图</Text>
              </Button>
            </View>

            <If when={browserResult()}>
              {(result) => (
                <View class="gap-2 border-t border-border pt-2">
                  <Text
                    testID="computer-browser-title"
                    class="text-xs font-medium text-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {result().title || "未命名页面"}
                  </Text>
                  <Text
                    testID="computer-browser-current-url"
                    class="text-[11px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {result().url}
                  </Text>

                  <If when={result().elements.length > 0}>
                    <View class="gap-1">
                      <Text class="text-xs font-medium text-foreground">
                        可交互元素 · 点击选择 ref
                      </Text>
                      <Each of={result().elements} key={(element) => element.ref}>
                        {(element) => (
                          <Button
                            testID={`computer-browser-element-${element().ref}`}
                            onPress={() => browserRefInput.set(element().ref)}
                            class={
                              browserRefInput() === element().ref
                                ? "flex-row items-center gap-2 rounded-(--radius) bg-primary/10 px-2 py-1"
                                : "flex-row items-center gap-2 rounded-(--radius) px-2 py-1 active:bg-muted"
                            }
                          >
                            <Text class="w-8 text-[11px] text-primary">
                              #{element().ref}
                            </Text>
                            <Text
                              class="flex-1 text-xs text-foreground"
                              style={{ numberOfLines: 1 }}
                            >
                              {element().text || element().placeholder || element().tag}
                            </Text>
                            <Text class="text-[10px] text-muted-foreground">
                              {element().tag}
                            </Text>
                          </Button>
                        )}
                      </Each>
                    </View>
                  </If>

                  <View class="flex-row flex-wrap items-center gap-1">
                    <Input
                      testID="computer-browser-ref"
                      value={browserRefInput()}
                      onChange={({ value }) => browserRefInput.set(value)}
                      placeholder="元素 ref"
                      style={{ flex: 1, ...fieldStyle }}
                    />
                    <Button
                      testID="computer-browser-click"
                      disabled={browserBusy() || browserRefInput().trim().length === 0}
                      onPress={() => {
                        void runBrowserAction("click", {
                          ref: browserRefInput().trim(),
                        });
                      }}
                      class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary-foreground">点击</Text>
                    </Button>
                  </View>

                  <View class="flex-row items-center gap-1">
                    <Input
                      testID="computer-browser-text"
                      value={browserTextInput()}
                      onChange={({ value }) => browserTextInput.set(value)}
                      placeholder="输入内容"
                      style={{ flex: 1, ...fieldStyle }}
                    />
                    <Button
                      testID="computer-browser-type"
                      disabled={browserBusy() || browserRefInput().trim().length === 0}
                      onPress={() => {
                        void runBrowserAction("type", {
                          ref: browserRefInput().trim(),
                          text: browserTextInput(),
                        });
                      }}
                      class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">输入</Text>
                    </Button>
                  </View>

                  <View class="flex-row flex-wrap items-center gap-1">
                    <Input
                      testID="computer-browser-key"
                      value={browserKeyInput()}
                      onChange={({ value }) => browserKeyInput.set(value)}
                      placeholder="Enter"
                      autoCapitalize="none"
                      autoCorrect={false}
                      style={{ flex: 1, ...fieldStyle }}
                    />
                    <Button
                      testID="computer-browser-key-send"
                      disabled={browserBusy() || browserKeyInput().trim().length === 0}
                      onPress={() => {
                        void runBrowserAction("key", {
                          key: browserKeyInput().trim(),
                        });
                      }}
                      class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">按键</Text>
                    </Button>
                    <Button
                      testID="computer-browser-scroll-up"
                      disabled={browserBusy()}
                      onPress={() => {
                        void runBrowserAction("scroll", { amount: -600 });
                      }}
                      class="rounded-(--radius) border border-border px-2 py-2 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">上滚</Text>
                    </Button>
                    <Button
                      testID="computer-browser-scroll-down"
                      disabled={browserBusy()}
                      onPress={() => {
                        void runBrowserAction("scroll", { amount: 600 });
                      }}
                      class="rounded-(--radius) border border-border px-2 py-2 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">下滚</Text>
                    </Button>
                  </View>

                  <If when={result().screenshot_png_base64}>
                    {(shot) => (
                      <View
                        style={{ height: 260 }}
                        class="overflow-hidden rounded-(--radius) border border-border bg-muted"
                      >
                        <Image
                          testID="computer-browser-screenshot-image"
                          src={`data:image/png;base64,${shot()}`}
                          style={{ flex: 1 }}
                        />
                      </View>
                    )}
                  </If>

                  <If when={result().text.trim().length > 0}>
                    <Scroll
                      style={{ maxHeight: 180 }}
                      contentStyle={{ padding: 10 }}
                      class="rounded-(--radius) bg-muted/50"
                    >
                      <Text
                        testID="computer-browser-text-output"
                        class="text-xs text-foreground"
                      >
                        {result().text}
                      </Text>
                    </Scroll>
                  </If>
                </View>
              )}
            </If>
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
          透传 JSON 帧（stdin / stdout / resize / exit），字节字段为 base64；浏览器控制通过
          POST /computers/&#123;id&#125;/browser 调用无头 Chromium，并在快照中返回可操作的 ref。
        </Text>
      </Scroll>
    </View>
  );
}
