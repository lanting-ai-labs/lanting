import { Scroll, signal, Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Input } from "nsh/base";

import {
  cancelGoal,
  completeGoal,
  confirmPlan,
  pauseGoal,
  resumeGoal,
  startGoal,
  updateGoal,
  updatePlan,
} from "../api";
import type {
  Goal,
  GoalInput,
  GoalRunOptions,
  Plan,
  PlanInput,
} from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export interface PlanGoalPanelProps {
  plans: Accessor<Plan[]>;
  goals: Accessor<Goal[]>;
  runOptions: Accessor<GoalRunOptions>;
  onRefresh: () => Promise<void>;
  onStarted: (goal: Goal) => void;
  onClose: () => void;
}

function planInput(plan: Plan): PlanInput {
  return {
    title: plan.title,
    objective: plan.objective,
    assumptions: plan.assumptions,
    steps: plan.steps.map((step) => ({
      title: step.title,
      detail: step.detail,
      completion_criteria: step.completion_criteria,
      checkpoint: step.checkpoint,
    })),
  };
}

function goalInput(goal: Goal): GoalInput {
  return {
    title: goal.title,
    objective: goal.objective,
    completion_criteria: goal.completion_criteria,
    steps: goal.steps.map((step) => ({
      title: step.title,
      detail: step.detail,
      completion_criteria: step.completion_criteria,
      checkpoint: step.checkpoint,
    })),
  };
}

function goalStatus(status: Goal["status"]): string {
  switch (status) {
    case "proposed":
      return "待确认";
    case "active":
      return "进行中";
    case "paused":
      return "已暂停";
    case "waiting_user":
      return "等待处理";
    case "awaiting_completion":
      return "等待完成确认";
    case "completed":
      return "已完成";
    case "cancelled":
      return "已取消";
  }
}

function pauseReason(goal: Goal): string {
  switch (goal.pause_reason) {
    case "checkpoint":
      return "已到检查点，确认后继续下一步。";
    case "step_blocked":
      return "当前步骤报告了阻塞，补充信息后可继续。";
    case "run_failed":
      return "上一次运行失败，可以重试当前步骤。";
    case "run_cancelled":
      return "上一次运行已取消，可以重新开始当前步骤。";
    case "step_outcome_unreported":
      return "当前运行没有报告步骤结果，需要你确认后重试。";
    case "user_paused":
      return "目标已由你暂停。";
    case "other_activity":
      return "同一会话开始其他对话后，目标已自动暂停。";
    case "actor_access_revoked":
      return "原执行者已失去空间访问权限，请由有权限的成员继续目标。";
    default:
      return "";
  }
}

export function PlanGoalPanel(props: PlanGoalPanelProps) {
  const tab = signal<"plans" | "goals">(
    props.plans().length > 0 ? "plans" : "goals",
  );
  const busy = signal(false);
  const message = signal<string | null>(null);
  const editingPlan = signal<Plan | null>(null);
  const planDraft = signal<PlanInput | null>(null);
  const editingGoal = signal<Goal | null>(null);
  const goalDraft = signal<GoalInput | null>(null);

  const latestPlan = (): Plan | null => {
    const plans = props.plans();
    return plans.find((plan) => plan.status === "draft") ?? plans[0] ?? null;
  };
  const currentGoal = (): Goal | null => {
    const goals = props.goals();
    return (
      goals.find((goal) =>
        ["proposed", "active", "paused", "waiting_user", "awaiting_completion"].includes(
          goal.status,
        ),
      ) ??
      goals[0] ??
      null
    );
  };

  const run = async (action: () => Promise<void>, success: string): Promise<void> => {
    if (busy()) return;
    busy.set(true);
    message.set(null);
    try {
      await action();
      await props.onRefresh();
      message.set(success);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const beginPlanEdit = (plan: Plan): void => {
    editingPlan.set(plan);
    planDraft.set(planInput(plan));
    message.set(null);
  };

  const beginGoalEdit = (goal: Goal): void => {
    editingGoal.set(goal);
    goalDraft.set(goalInput(goal));
    message.set(null);
  };

  const savePlan = async (): Promise<void> => {
    const plan = editingPlan();
    const draft = planDraft();
    if (!plan || !draft) return;
    await run(async () => {
      await updatePlan(plan.id, draft);
      editingPlan.set(null);
      planDraft.set(null);
    }, "计划已保存");
  };

  const saveGoal = async (): Promise<void> => {
    const goal = editingGoal();
    const draft = goalDraft();
    if (!goal || !draft) return;
    await run(async () => {
      await updateGoal(goal.id, draft);
      editingGoal.set(null);
      goalDraft.set(null);
    }, "目标已保存");
  };

  const startProposed = async (goal: Goal): Promise<void> => {
    await run(async () => {
      const started = await startGoal(goal.id, props.runOptions());
      props.onStarted(started);
    }, "目标已开始");
  };

  const resume = async (goal: Goal): Promise<void> => {
    await run(async () => {
      const resumed = await resumeGoal(goal.id, props.runOptions());
      props.onStarted(resumed);
    }, "已继续执行");
  };

  const confirm = async (plan: Plan): Promise<void> => {
    await run(async () => {
      const result = await confirmPlan(plan.id, props.runOptions());
      props.onStarted(result.goal);
    }, "计划已确认，目标已开始");
  };

  const updatePlanStep = (
    index: number,
    patch: Partial<PlanInput["steps"][number]>,
  ): void => {
    planDraft.update((draft) =>
      draft
        ? {
            ...draft,
            steps: draft.steps.map((step, position) =>
              position === index ? { ...step, ...patch } : step,
            ),
          }
        : draft,
    );
  };

  const updateGoalStep = (
    index: number,
    patch: Partial<GoalInput["steps"][number]>,
  ): void => {
    goalDraft.update((draft) =>
      draft
        ? {
            ...draft,
            steps: draft.steps.map((step, position) =>
              position === index ? { ...step, ...patch } : step,
            ),
          }
        : draft,
    );
  };

  const addPlanStep = (): void => {
    planDraft.update((draft) =>
      draft
        ? {
            ...draft,
            steps: [
              ...draft.steps,
              {
                title: "新步骤",
                detail: "",
                completion_criteria: "",
                checkpoint: false,
              },
            ],
          }
        : draft,
    );
  };

  const addGoalStep = (): void => {
    goalDraft.update((draft) =>
      draft
        ? {
            ...draft,
            steps: [
              ...draft.steps,
              {
                title: "新步骤",
                detail: "",
                completion_criteria: "",
                checkpoint: false,
              },
            ],
          }
        : draft,
    );
  };

  return (
    <View class="h-full bg-background">
      <View class="h-14 flex-row items-center justify-between border-b border-border px-4">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">计划与目标</Text>
          <Text class="text-[11px] text-muted-foreground">
            确认后执行，检查点与阻塞会停下等待处理
          </Text>
        </View>
        <Button
          testID="close-plan-goal"
          onPress={props.onClose}
          class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
        >
          <Text class="text-lg text-muted-foreground">×</Text>
        </Button>
      </View>

      <View class="flex-row gap-1 border-b border-border px-4 py-2">
        <Button
          testID="plan-goal-plans-tab"
          onPress={() => tab.set("plans")}
          class={
            tab() === "plans"
              ? "rounded-[7px] bg-secondary px-3 py-1.5"
              : "rounded-[7px] px-3 py-1.5 active:bg-accent"
          }
        >
          <Text class="text-xs font-medium text-foreground">
            计划 · {props.plans().length}
          </Text>
        </Button>
        <Button
          testID="plan-goal-goals-tab"
          onPress={() => tab.set("goals")}
          class={
            tab() === "goals"
              ? "rounded-[7px] bg-secondary px-3 py-1.5"
              : "rounded-[7px] px-3 py-1.5 active:bg-accent"
          }
        >
          <Text class="text-xs font-medium text-foreground">
            目标 · {props.goals().length}
          </Text>
        </Button>
      </View>

      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 16, gap: 14 }}>
        <If when={Boolean(message())}>
          <Text
            testID="plan-goal-message"
            class="rounded-[8px] border border-border bg-secondary px-3 py-2 text-xs text-foreground"
          >
            {message()}
          </Text>
        </If>

        <If when={tab() === "plans"}>
          <If when={Boolean(latestPlan())}>
            <View class="gap-3 rounded-[8px] border border-border bg-card p-4">
              <View class="flex-row items-start justify-between gap-3">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-[11px] font-semibold text-primary">
                    {latestPlan()?.status === "draft" ? "计划草稿" : "已确认计划"}
                  </Text>
                  <Text class="text-base font-semibold text-foreground">
                    {latestPlan()?.title}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {latestPlan()?.objective}
                  </Text>
                </View>
                <Text class="rounded-full bg-secondary px-2 py-0.5 text-[10px] text-muted-foreground">
                  v{latestPlan()?.version}
                </Text>
              </View>

              <If when={!editingPlan()}>
                <View class="gap-2">
                  <Each of={latestPlan()?.steps ?? []} key={(step) => step.id}>
                    {(step) => (
                      <View class="flex-row gap-2 rounded-[7px] bg-secondary/55 px-3 py-2">
                        <Text class="text-xs font-semibold text-muted-foreground">
                          {step().position + 1}
                        </Text>
                        <View class="min-w-0 flex-1 gap-0.5">
                          <Text class="text-xs font-medium text-foreground">
                            {step().title}
                          </Text>
                          <Text class="text-[11px] text-muted-foreground">
                            {step().detail}
                          </Text>
                          <If when={step().checkpoint}>
                            <Text class="text-[10px] font-medium text-primary">
                              完成后检查点
                            </Text>
                          </If>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
                <View class="flex-row justify-end gap-2">
                  <If when={latestPlan()?.status === "draft"}>
                    <Button
                      testID="edit-plan"
                      onPress={() => {
                        const plan = latestPlan();
                        if (plan) beginPlanEdit(plan);
                      }}
                      class="rounded-[7px] border border-border px-3 py-2 active:bg-accent"
                    >
                      <Text class="text-xs text-foreground">编辑</Text>
                    </Button>
                    <Button
                      testID="confirm-plan"
                      disabled={busy()}
                      onPress={() => {
                        const plan = latestPlan();
                        if (plan) void confirm(plan);
                      }}
                      class="rounded-[7px] bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary-foreground">
                        {busy() ? "正在启动…" : "确认并开始"}
                      </Text>
                    </Button>
                  </If>
                </View>
              </If>

              <If when={Boolean(editingPlan() && planDraft())}>
                <View class="gap-2">
                  <Input
                    testID="edit-plan-title"
                    value={planDraft()?.title ?? ""}
                    onChange={({ value }) =>
                      planDraft.update((draft) => (draft ? { ...draft, title: value } : draft))
                    }
                    style={fieldStyle}
                  />
                  <Input
                    testID="edit-plan-objective"
                    value={planDraft()?.objective ?? ""}
                    multiline
                    onChange={({ value }) =>
                      planDraft.update((draft) =>
                        draft ? { ...draft, objective: value } : draft,
                      )
                    }
                    style={{ ...fieldStyle, minHeight: 64 }}
                  />
                  <Input
                    value={planDraft()?.assumptions.join("\n") ?? ""}
                    multiline
                    placeholder="假设与约束，每行一条"
                    onChange={({ value }) =>
                      planDraft.update((draft) =>
                        draft
                          ? {
                              ...draft,
                              assumptions: value
                                .split("\n")
                                .map((item) => item.trim())
                                .filter(Boolean),
                            }
                          : draft,
                      )
                    }
                    style={{ ...fieldStyle, minHeight: 52 }}
                  />
                  <Each of={planDraft()?.steps ?? []} key={(_, index) => String(index)}>
                    {(step, index) => (
                      <View class="gap-1.5 rounded-[7px] border border-border p-2.5">
                        <Input
                          value={step().title}
                          onChange={({ value }) => updatePlanStep(index(), { title: value })}
                          style={fieldStyle}
                        />
                        <Input
                          value={step().detail}
                          multiline
                          onChange={({ value }) => updatePlanStep(index(), { detail: value })}
                          style={{ ...fieldStyle, minHeight: 52 }}
                        />
                        <Input
                          value={step().completion_criteria}
                          multiline
                          placeholder="完成标准"
                          onChange={({ value }) =>
                            updatePlanStep(index(), { completion_criteria: value })
                          }
                          style={{ ...fieldStyle, minHeight: 44 }}
                        />
                        <Button
                          onPress={() =>
                            updatePlanStep(index(), {
                              checkpoint: !step().checkpoint,
                            })
                          }
                          class="self-start rounded-[7px] border border-border px-2.5 py-1.5 active:bg-accent"
                        >
                          <Text class="text-[11px] text-muted-foreground">
                            检查点：{step().checkpoint ? "开" : "关"}
                          </Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                  <Button
                    onPress={addPlanStep}
                    class="rounded-[7px] border border-border px-3 py-2 active:bg-accent"
                  >
                    <Text class="text-xs text-foreground">添加步骤</Text>
                  </Button>
                  <View class="flex-row justify-end gap-2">
                    <Button
                      onPress={() => {
                        editingPlan.set(null);
                        planDraft.set(null);
                      }}
                      class="rounded-[7px] px-3 py-2 active:bg-accent"
                    >
                      <Text class="text-xs text-muted-foreground">取消</Text>
                    </Button>
                    <Button
                      testID="save-plan"
                      disabled={busy()}
                      onPress={() => void savePlan()}
                      class="rounded-[7px] bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary-foreground">保存计划</Text>
                    </Button>
                  </View>
                </View>
              </If>
            </View>
          </If>
          <If when={!latestPlan()}>
            <Text class="py-10 text-center text-sm text-muted-foreground">
              在输入区选择“计划”，助手会生成可编辑方案。
            </Text>
          </If>
        </If>

        <If when={tab() === "goals"}>
          <If when={Boolean(currentGoal())}>
            <View class="gap-3 rounded-[8px] border border-border bg-card p-4">
              <View class="gap-1">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-[11px] font-semibold text-primary">
                    目标 · {goalStatus(currentGoal()!.status)}
                  </Text>
                  <Text class="text-[10px] text-muted-foreground">
                    {currentGoal()!.steps.filter((step) => step.status === "completed").length}
                    /{currentGoal()!.steps.length} 步
                  </Text>
                </View>
                <Text class="text-base font-semibold text-foreground">
                  {currentGoal()!.title}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {currentGoal()!.objective}
                </Text>
                <If when={Boolean(pauseReason(currentGoal()!))}>
                  <Text class="mt-1 rounded-[7px] bg-secondary px-3 py-2 text-xs text-foreground">
                    {pauseReason(currentGoal()!)}
                  </Text>
                </If>
              </View>

              <View class="gap-2">
                <Each of={currentGoal()!.steps} key={(step) => step.id}>
                  {(step) => (
                    <View class="flex-row gap-2 rounded-[7px] bg-secondary/55 px-3 py-2">
                      <Text class="text-xs font-semibold text-muted-foreground">
                        {step().position + 1}
                      </Text>
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text class="text-xs font-medium text-foreground">
                          {step().title}
                        </Text>
                        <Text class="text-[11px] text-muted-foreground">
                          {step().status === "completed"
                            ? "已完成"
                            : step().status === "in_progress"
                              ? "执行中"
                              : step().status === "blocked"
                                ? "已阻塞"
                                : step().status === "skipped"
                                  ? "已跳过"
                                  : step().checkpoint
                                    ? "待执行 · 完成后检查"
                                    : "待执行"}
                        </Text>
                      </View>
                    </View>
                  )}
                </Each>
              </View>

              <If when={currentGoal()!.status === "proposed" && !editingGoal()}>
                <View class="flex-row justify-end gap-2">
                  <Button
                    onPress={() => beginGoalEdit(currentGoal()!)}
                    class="rounded-[7px] border border-border px-3 py-2 active:bg-accent"
                  >
                    <Text class="text-xs text-foreground">编辑提案</Text>
                  </Button>
                  <Button
                    testID="start-goal"
                    disabled={busy()}
                    onPress={() => void startProposed(currentGoal()!)}
                    class="rounded-[7px] bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                  >
                    <Text class="text-xs text-primary-foreground">确认并开始</Text>
                  </Button>
                </View>
              </If>

              <If when={Boolean(editingGoal() && goalDraft())}>
                <View class="gap-2">
                  <Input
                    value={goalDraft()?.title ?? ""}
                    onChange={({ value }) =>
                      goalDraft.update((draft) => (draft ? { ...draft, title: value } : draft))
                    }
                    style={fieldStyle}
                  />
                  <Input
                    value={goalDraft()?.objective ?? ""}
                    multiline
                    onChange={({ value }) =>
                      goalDraft.update((draft) =>
                        draft ? { ...draft, objective: value } : draft,
                      )
                    }
                    style={{ ...fieldStyle, minHeight: 60 }}
                  />
                  <Input
                    value={goalDraft()?.completion_criteria ?? ""}
                    multiline
                    placeholder="整体完成标准"
                    onChange={({ value }) =>
                      goalDraft.update((draft) =>
                        draft ? { ...draft, completion_criteria: value } : draft,
                      )
                    }
                    style={{ ...fieldStyle, minHeight: 52 }}
                  />
                  <Each of={goalDraft()?.steps ?? []} key={(_, index) => String(index)}>
                    {(step, index) => (
                      <View class="gap-1.5 rounded-[7px] border border-border p-2.5">
                        <Input
                          value={step().title}
                          onChange={({ value }) => updateGoalStep(index(), { title: value })}
                          style={fieldStyle}
                        />
                        <Input
                          value={step().detail}
                          multiline
                          onChange={({ value }) => updateGoalStep(index(), { detail: value })}
                          style={{ ...fieldStyle, minHeight: 50 }}
                        />
                        <Input
                          value={step().completion_criteria}
                          multiline
                          placeholder="完成标准"
                          onChange={({ value }) =>
                            updateGoalStep(index(), { completion_criteria: value })
                          }
                          style={{ ...fieldStyle, minHeight: 44 }}
                        />
                        <Button
                          onPress={() =>
                            updateGoalStep(index(), {
                              checkpoint: !step().checkpoint,
                            })
                          }
                          class="self-start rounded-[7px] border border-border px-2.5 py-1.5 active:bg-accent"
                        >
                          <Text class="text-[11px] text-muted-foreground">
                            检查点：{step().checkpoint ? "开" : "关"}
                          </Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                  <Button
                    onPress={addGoalStep}
                    class="rounded-[7px] border border-border px-3 py-2 active:bg-accent"
                  >
                    <Text class="text-xs text-foreground">添加步骤</Text>
                  </Button>
                  <View class="flex-row justify-end gap-2">
                    <Button
                      onPress={() => {
                        editingGoal.set(null);
                        goalDraft.set(null);
                      }}
                      class="rounded-[7px] px-3 py-2 active:bg-accent"
                    >
                      <Text class="text-xs text-muted-foreground">取消</Text>
                    </Button>
                    <Button
                      disabled={busy()}
                      onPress={() => void saveGoal()}
                      class="rounded-[7px] bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary-foreground">保存提案</Text>
                    </Button>
                  </View>
                </View>
              </If>

              <If
                when={
                  !editingGoal() &&
                  ["active", "paused", "waiting_user", "awaiting_completion"].includes(
                    currentGoal()!.status,
                  )
                }
              >
                <View class="flex-row flex-wrap justify-end gap-2">
                  <If
                    when={["paused", "waiting_user"].includes(currentGoal()!.status)}
                  >
                    <Button
                      onPress={() => beginGoalEdit(currentGoal()!)}
                      class="rounded-[7px] border border-border px-3 py-2 active:bg-accent"
                    >
                      <Text class="text-xs text-foreground">调整步骤</Text>
                    </Button>
                  </If>
                  <If
                    when={["active", "waiting_user"].includes(currentGoal()!.status)}
                  >
                    <Button
                      disabled={busy()}
                      onPress={() => void run(async () => {
                        await pauseGoal(currentGoal()!.id);
                      }, "目标已暂停")}
                      class="rounded-[7px] border border-border px-3 py-2 active:bg-accent disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">暂停</Text>
                    </Button>
                  </If>
                  <If
                    when={["paused", "waiting_user"].includes(currentGoal()!.status)}
                  >
                    <Button
                      testID="resume-goal"
                      disabled={busy()}
                      onPress={() => void resume(currentGoal()!)}
                      class="rounded-[7px] bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary-foreground">继续执行</Text>
                    </Button>
                  </If>
                  <If
                    when={["awaiting_completion", "waiting_user"].includes(
                      currentGoal()!.status,
                    )}
                  >
                    <Button
                      disabled={busy()}
                      onPress={() => void run(async () => {
                        await completeGoal(currentGoal()!.id);
                      }, "目标已完成")}
                      class="rounded-[7px] bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary-foreground">确认完成</Text>
                    </Button>
                  </If>
                  <Button
                    disabled={busy()}
                    onPress={() => void run(async () => {
                      await cancelGoal(currentGoal()!.id);
                    }, "目标已取消")}
                    class="rounded-[7px] px-3 py-2 active:bg-destructive/10 disabled:opacity-50"
                  >
                    <Text class="text-xs text-destructive">取消目标</Text>
                  </Button>
                </View>
              </If>
            </View>
          </If>
          <If when={!currentGoal()}>
            <Text class="py-10 text-center text-sm text-muted-foreground">
              在输入区选择“目标”，助手会先提出可确认的目标和步骤。
            </Text>
          </If>
        </If>
      </Scroll>
    </View>
  );
}
