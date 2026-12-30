mod api;
mod commands;
mod config;

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "lanting-cli",
    version,
    about = "Lanting command line client",
    propagate_version = true
)]
pub struct Cli {
    /// Server URL (overrides client.json and LANTING_SERVER_URL).
    #[arg(long, global = true, env = "LANTING_SERVER_URL")]
    pub server: Option<String>,
    /// Bearer token for this invocation (overrides stored credentials).
    #[arg(long, global = true, env = "LANTING_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    /// Active space UUID (overrides cli.json and LANTING_SPACE).
    #[arg(long, global = true, env = "LANTING_SPACE")]
    pub space: Option<String>,
    /// Print compact single-line JSON.
    #[arg(long, global = true)]
    pub compact: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Config(ConfigArgs),
    Auth(AuthArgs),
    Me(MeArgs),
    Spaces(SpacesArgs),
    Sessions(SessionsArgs),
    Chat(ChatArgs),
    Runs(RunsArgs),
    Models(ModelsArgs),
    Projects(ProjectsArgs),
    Agents(AgentsArgs),
    Knowledge(KnowledgeArgs),
    Files(FilesArgs),
    Media(MediaArgs),
    Memories(MemoriesArgs),
    Tasks(TasksArgs),
    Connectors(ConnectorsArgs),
    Artifacts(ArtifactsArgs),
    Sites(SitesArgs),
    Mcp(McpArgs),
    Skills(SkillsArgs),
    Plugins(PluginsArgs),
    Hooks(HooksArgs),
    Integrations(IntegrationsArgs),
    Credentials(CredentialsArgs),
    ApiKeys(ApiKeysArgs),
    ServiceAccounts(ServiceAccountsArgs),
    Computers(ComputersArgs),
    Environments(EnvironmentsArgs),
    Secrets(SecretsArgs),
    Usage(UsageArgs),
    Notifications(NotificationsArgs),
    Activity(ActivityArgs),
    Pulse(PulseArgs),
    Search(SearchArgs),
    Prompts(PromptsArgs),
    Imports(ImportsArgs),
    Workspace(WorkspaceArgs),
    Api(ApiArgs),
}

#[derive(Args, Debug)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub cmd: ConfigCmd,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCmd {
    /// Show resolved server, space and stored token status.
    Show,
    /// Save the server URL into the shared client.json.
    SetServer {
        url: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Set the active space used by CLI requests.
    UseSpace { space_id: String },
    /// Set the default model stored for CLI convenience.
    SetDefaultModel { model: String },
}

#[derive(Args, Debug)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub cmd: AuthCmd,
}

#[derive(Subcommand, Debug)]
pub enum AuthCmd {
    /// Show public auth configuration and current login state.
    Status,
    /// Log in with email/password or store a bearer token.
    Login {
        #[arg(long)]
        email: Option<String>,
        #[arg(long, env = "LANTING_PASSWORD", hide_env_values = true)]
        password: Option<String>,
        #[arg(long)]
        token: Option<String>,
    },
    /// Remove stored credentials.
    Logout,
    /// Change the current account password.
    ChangePassword { current: String, new: String },
    /// Complete first-login workspace initialization.
    Setup {
        name: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        default_model: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct MeArgs {
    #[command(subcommand)]
    pub cmd: MeCmd,
}

#[derive(Subcommand, Debug)]
pub enum MeCmd {
    Show,
    Update {
        #[arg(long)]
        display_name: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Export,
    Delete {
        #[arg(long)]
        yes: bool,
    },
    BuilderShow,
    BuilderSet {
        name: String,
        #[arg(long)]
        website: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    BuilderVerify,
    PublicShow,
    PublicSet {
        slug: String,
        #[arg(long)]
        bio: Option<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        public: Option<bool>,
        #[arg(long)]
        data: Option<String>,
    },
    PublicAddSite {
        site_id: String,
    },
    PublicRemoveSite {
        site_id: String,
    },
    PinStatus,
    PinSet {
        pin: String,
        #[arg(long)]
        current_pin: Option<String>,
    },
    PinClear {
        pin: String,
    },
    Unlock {
        pin: String,
    },
}

#[derive(Args, Debug)]
pub struct SpacesArgs {
    #[command(subcommand)]
    pub cmd: SpacesCmd,
}

#[derive(Subcommand, Debug)]
pub enum SpacesCmd {
    List,
    Create {
        name: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        parent: Option<String>,
        #[arg(long)]
        no_inherit: bool,
        #[arg(long)]
        default_model: Option<String>,
        #[arg(long)]
        instructions: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Delete {
        id: String,
    },
    Use {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct SessionsArgs {
    #[command(subcommand)]
    pub cmd: SessionsCmd,
}

#[derive(Subcommand, Debug)]
pub enum SessionsCmd {
    List {
        #[arg(long)]
        project: Option<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        archived: Option<bool>,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        offset: Option<u32>,
    },
    Create {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        temporary: Option<bool>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        group_chat: Option<bool>,
        #[arg(long)]
        participants: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Search {
        query: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        offset: Option<u32>,
    },
    Messages {
        id: String,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        before: Option<String>,
    },
    Rename {
        id: String,
        title: String,
    },
    Pin {
        id: String,
        #[arg(long)]
        off: bool,
    },
    Archive {
        id: String,
        #[arg(long)]
        off: bool,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
    Bulk {
        action: String,
        #[arg(long)]
        ids: Option<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        all: Option<bool>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        target_project: Option<String>,
        #[arg(long)]
        confirm: Option<String>,
    },
    Export {
        id: String,
        #[arg(long, default_value = "markdown")]
        format: String,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    Share {
        id: String,
        #[arg(long)]
        expires: Option<u32>,
    },
    Shares {
        id: String,
    },
    RevokeShare {
        share_id: String,
    },
    Fork {
        token: String,
    },
    DraftGet {
        id: String,
    },
    DraftSet {
        id: String,
        text: String,
    },
    Lock {
        id: String,
    },
    Unlock {
        id: String,
    },
    Feedback {
        id: String,
    },
    SetFeedback {
        message_id: String,
        rating: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Family {
        id: String,
    },
    Participants {
        id: String,
    },
    AddParticipants {
        id: String,
        user_ids: String,
    },
    RemoveParticipant {
        id: String,
        user_id: String,
    },
    Reads {
        id: String,
    },
    MarkRead {
        id: String,
        message_id: String,
    },
}

#[derive(Args, Debug)]
pub struct ChatArgs {
    /// User message text.
    pub message: String,
    /// Existing session id; omitted creates a new session.
    #[arg(long)]
    pub session: Option<String>,
    #[arg(long)]
    pub project: Option<String>,
    #[arg(long)]
    pub title: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub agent: Option<String>,
    #[arg(long)]
    pub reasoning: Option<String>,
    #[arg(long, default_value = "request")]
    pub permission: String,
    #[arg(long)]
    pub mode: Option<String>,
    #[arg(long)]
    pub max_steps: Option<u32>,
    /// Attach files (text, image or document).
    #[arg(long = "attach")]
    pub attachments: Vec<PathBuf>,
    /// Knowledge collection ids for this run.
    #[arg(long = "knowledge")]
    pub knowledge: Vec<String>,
    /// MCP account selections as SERVER_ID:CONNECTION_ID.
    #[arg(long = "mcp-account")]
    pub mcp_accounts: Vec<String>,
    /// Queue the run and print its id without streaming.
    #[arg(long)]
    pub no_stream: bool,
    /// Automatically approve pending tool approvals while streaming.
    #[arg(long)]
    pub approve: bool,
    /// Print raw run events as JSON lines while streaming.
    #[arg(long)]
    pub events: bool,
}

#[derive(Args, Debug)]
pub struct RunsArgs {
    #[command(subcommand)]
    pub cmd: RunsCmd,
}

#[derive(Subcommand, Debug)]
pub enum RunsCmd {
    Cancel {
        id: String,
    },
    Events {
        id: String,
        #[arg(long)]
        from_seq: Option<u64>,
        #[arg(long)]
        verbose: bool,
    },
    Tree {
        id: String,
    },
    Approvals {
        id: String,
    },
    Approve {
        id: String,
    },
    Deny {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct ModelsArgs {
    #[command(subcommand)]
    pub cmd: ModelsCmd,
}

#[derive(Subcommand, Debug)]
pub enum ModelsCmd {
    List {
        #[arg(long)]
        all: bool,
    },
    /// List provider adapters supported by platform model credentials.
    Providers,
    Configs {
        #[arg(long)]
        scope: Option<String>,
    },
    ConfigCreate {
        #[arg(long)]
        scope: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    ConfigUpdate {
        id: String,
        #[arg(long)]
        data: String,
    },
    ConfigDelete {
        id: String,
    },
    Fetch {
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        config_id: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct ConnectorsArgs {
    #[command(subcommand)]
    pub cmd: ConnectorsCmd,
}

#[derive(Subcommand, Debug)]
pub enum ConnectorsCmd {
    /// List custom data-source connectors in the active space.
    List,
    /// Create a Webhook connector bound to an Agent.
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        agent_id: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        enabled: Option<bool>,
        #[arg(long)]
        data: Option<String>,
    },
    /// Update a connector with a JSON patch.
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    /// Delete one connector and invalidate its Webhook URL.
    Delete { id: String },
    /// Rotate a connector's Webhook URL and print the new token once.
    RotateToken { id: String },
    /// Queue one connector run immediately.
    Trigger { id: String },
}

#[derive(Args, Debug)]
pub struct ProjectsArgs {
    #[command(subcommand)]
    pub cmd: ProjectsCmd,
}

#[derive(Subcommand, Debug)]
pub enum ProjectsCmd {
    List,
    Create {
        name: String,
        #[arg(long)]
        instructions: Option<String>,
        #[arg(long)]
        default_model: Option<String>,
        #[arg(long)]
        visibility: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
    Members {
        id: String,
    },
    SetMember {
        id: String,
        user_id: String,
        role: String,
    },
    RemoveMember {
        id: String,
        user_id: String,
    },
    Shares {
        id: String,
    },
    Share {
        id: String,
        #[arg(long)]
        expires: Option<u32>,
    },
    RevokeShare {
        share_id: String,
    },
    Import {
        token: String,
    },
}

#[derive(Args, Debug)]
pub struct AgentsArgs {
    #[command(subcommand)]
    pub cmd: AgentsCmd,
}

#[derive(Subcommand, Debug)]
pub enum AgentsCmd {
    List,
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        system_prompt: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
    Draft {
        description: String,
        #[arg(long)]
        model: Option<String>,
    },
    Versions {
        id: String,
    },
    Restore {
        id: String,
        version: i32,
    },
    Publish {
        id: String,
        #[arg(long)]
        category: String,
        #[arg(long)]
        data: Option<String>,
    },
    Unpublish {
        id: String,
    },
    StoreList {
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        sort: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        offset: Option<u32>,
    },
    StoreGet {
        id: String,
    },
    StoreInstall {
        id: String,
    },
    StoreFavorite {
        id: String,
        #[arg(long)]
        off: bool,
    },
    Share {
        id: String,
        #[arg(long)]
        expires: Option<u32>,
    },
    Shares {
        id: String,
    },
    RevokeShare {
        share_id: String,
    },
    ImportShare {
        token: String,
    },
    Templates,
    ActionsImport {
        openapi: String,
        #[arg(long)]
        base_url: Option<String>,
    },
    ActionOAuthStart {
        id: String,
        name: String,
    },
    ActionOAuthDisconnect {
        id: String,
        name: String,
    },
}

#[derive(Args, Debug)]
pub struct KnowledgeArgs {
    #[command(subcommand)]
    pub cmd: KnowledgeCmd,
}

#[derive(Subcommand, Debug)]
pub enum KnowledgeCmd {
    Collections {
        #[arg(long)]
        project: Option<String>,
    },
    CollectionCreate {
        name: String,
        #[arg(long)]
        project: Option<String>,
    },
    CollectionRename {
        id: String,
        name: String,
    },
    CollectionDelete {
        id: String,
    },
    Documents {
        #[arg(long)]
        collection: Option<String>,
        #[arg(long)]
        project: Option<String>,
    },
    DocumentAdd {
        #[arg(long)]
        collection: Option<String>,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "text/markdown")]
        mime: String,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    DocumentDelete {
        id: String,
    },
    Search {
        query: String,
        #[arg(long)]
        collection: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        top_k: Option<u32>,
    },
    Chunk {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct FilesArgs {
    #[command(subcommand)]
    pub cmd: FilesCmd,
}

#[derive(Subcommand, Debug)]
pub enum FilesCmd {
    List {
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        offset: Option<u32>,
    },
    Upload {
        path: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        mime: Option<String>,
    },
    Get {
        id: String,
    },
    Export {
        id: String,
    },
    Download {
        id: String,
        #[arg(long)]
        output: PathBuf,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct MediaArgs {
    #[command(subcommand)]
    pub cmd: MediaCmd,
}

#[derive(Subcommand, Debug)]
pub enum MediaCmd {
    List {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
    },
}

#[derive(Args, Debug)]
pub struct MemoriesArgs {
    #[command(subcommand)]
    pub cmd: MemoriesCmd,
}

#[derive(Subcommand, Debug)]
pub enum MemoriesCmd {
    List,
    Create {
        #[arg(long)]
        scope: String,
        #[arg(long)]
        content: String,
        #[arg(long)]
        pinned: bool,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct TasksArgs {
    #[command(subcommand)]
    pub cmd: TasksCmd,
}

#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum TasksCmd {
    List,
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        schedule_kind: String,
        #[arg(long)]
        interval_minutes: Option<u32>,
        #[arg(long)]
        timezone: Option<String>,
        #[arg(long)]
        run_time: Option<String>,
        #[arg(long)]
        weekdays: Option<String>,
        #[arg(long)]
        day_of_month: Option<u32>,
        #[arg(long)]
        run_at: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        session: Option<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        enabled: Option<bool>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
    RunNow {
        id: String,
    },
    WebhookCreate {
        id: String,
    },
    WebhookDelete {
        id: String,
    },
    Shares {
        id: String,
    },
    Share {
        id: String,
        #[arg(long)]
        expires: Option<u32>,
    },
    RevokeShare {
        share_id: String,
    },
    Import {
        token: String,
    },
}

#[derive(Args, Debug)]
pub struct ArtifactsArgs {
    #[command(subcommand)]
    pub cmd: ArtifactsCmd,
}

#[derive(Subcommand, Debug)]
pub enum ArtifactsCmd {
    List {
        session: String,
    },
    SpaceList {
        #[arg(long)]
        limit: Option<u32>,
    },
    Get {
        id: String,
    },
    Create {
        #[arg(long)]
        session: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        content: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
    Versions {
        id: String,
    },
    Restore {
        id: String,
        version: i32,
    },
    Export {
        id: String,
        #[arg(long, default_value = "original")]
        format: String,
        #[arg(long)]
        expires: Option<u32>,
    },
    Shares {
        id: String,
    },
    Share {
        id: String,
        #[arg(long)]
        expires: Option<u32>,
    },
    RevokeShare {
        share_id: String,
    },
    Import {
        token: String,
    },
    Comments {
        id: String,
    },
    CommentAdd {
        id: String,
        body: String,
    },
    CommentResolve {
        id: String,
        comment_id: String,
        #[arg(long)]
        reopen: bool,
    },
    CommentDelete {
        id: String,
        comment_id: String,
    },
    SiteGet {
        id: String,
    },
    SitePublish {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    SiteUnpublish {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct SitesArgs {
    #[command(subcommand)]
    pub cmd: SitesCmd,
}

#[derive(Subcommand, Debug)]
pub enum SitesCmd {
    List,
    Remix { slug: String },
}

#[derive(Args, Debug)]
pub struct McpArgs {
    #[command(subcommand)]
    pub cmd: McpCmd,
}

#[derive(Subcommand, Debug)]
pub enum McpCmd {
    List,
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        transport: String,
        #[arg(long)]
        endpoint: Option<String>,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        oauth_enabled: Option<bool>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
    OAuthStart {
        id: String,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        account_hint: Option<String>,
    },
    OAuthDefault {
        id: String,
        connection_id: String,
    },
    OAuthDisconnect {
        id: String,
        connection_id: Option<String>,
    },
    CallApp {
        name: String,
        #[arg(long)]
        arguments: String,
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        approved: Option<bool>,
    },
}

#[derive(Args, Debug)]
pub struct SkillsArgs {
    #[command(subcommand)]
    pub cmd: SkillsCmd,
}

#[derive(Subcommand, Debug)]
pub enum SkillsCmd {
    List,
    Import {
        #[arg(long)]
        repository_url: Option<String>,
        #[arg(long)]
        markdown: Option<String>,
        #[arg(long)]
        zip_base64: Option<String>,
        #[arg(long)]
        zip_name: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct PluginsArgs {
    #[command(subcommand)]
    pub cmd: PluginsCmd,
}

#[derive(Subcommand, Debug)]
pub enum PluginsCmd {
    List,
    Create {
        #[arg(long)]
        plugin_id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct HooksArgs {
    #[command(subcommand)]
    pub cmd: HooksCmd,
}

#[derive(Subcommand, Debug)]
pub enum HooksCmd {
    List,
    Create {
        #[arg(long)]
        data: String,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct IntegrationsArgs {
    #[command(subcommand)]
    pub cmd: IntegrationsCmd,
}

#[derive(Subcommand, Debug)]
pub enum IntegrationsCmd {
    GitHubStatus,
    GitHubConnect { token: String },
    GitHubDisconnect,
    GitLabStatus,
    GitLabConnect { token: String },
    GitLabDisconnect,
}

#[derive(Args, Debug)]
pub struct CredentialsArgs {
    #[command(subcommand)]
    pub cmd: CredentialsCmd,
}

#[derive(Subcommand, Debug)]
pub enum CredentialsCmd {
    List,
    Create {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        api_key: String,
        #[arg(long)]
        label: Option<String>,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct ApiKeysArgs {
    #[command(subcommand)]
    pub cmd: ApiKeysCmd,
}

#[derive(Subcommand, Debug)]
pub enum ApiKeysCmd {
    List,
    Create {
        name: String,
        #[arg(long)]
        scopes: Option<String>,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct ServiceAccountsArgs {
    #[command(subcommand)]
    pub cmd: ServiceAccountsCmd,
}

#[derive(Subcommand, Debug)]
pub enum ServiceAccountsCmd {
    List,
    Create {
        name: String,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Update {
        id: String,
        #[arg(long)]
        enabled: bool,
    },
    Delete {
        id: String,
    },
    Tokens {
        id: String,
    },
    TokenCreate {
        id: String,
        name: String,
        #[arg(long)]
        scopes: Option<String>,
        #[arg(long)]
        ttl: Option<u32>,
        #[arg(long)]
        data: Option<String>,
    },
    TokenRevoke {
        id: String,
        token_id: String,
    },
}

#[derive(Args, Debug)]
pub struct ComputersArgs {
    #[command(subcommand)]
    pub cmd: ComputersCmd,
}

#[derive(Subcommand, Debug)]
pub enum ComputersCmd {
    List,
    Create {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        image: Option<String>,
        #[arg(long)]
        cpu_limit: Option<u32>,
        #[arg(long)]
        memory_mb: Option<u32>,
        #[arg(long)]
        environment_id: Option<String>,
        #[arg(long)]
        data: Option<String>,
    },
    Get {
        id: String,
    },
    Delete {
        id: String,
    },
    Exec {
        id: String,
        command: String,
        #[arg(long, default_value = ".")]
        cwd: String,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    FsList {
        id: String,
        #[arg(long, default_value = ".")]
        path: String,
    },
    FsRead {
        id: String,
        path: String,
    },
    FsWrite {
        id: String,
        path: String,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Control the headless browser inside a cloud computer.
    Browser {
        id: String,
        #[arg(long)]
        action: String,
        #[arg(long)]
        url: Option<String>,
        #[arg(long = "ref")]
        element_ref: Option<String>,
        #[arg(long)]
        selector: Option<String>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        key: Option<String>,
        #[arg(long)]
        amount: Option<i32>,
        #[arg(long)]
        full_page: bool,
        #[arg(long)]
        data: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct EnvironmentsArgs {
    #[command(subcommand)]
    pub cmd: EnvironmentsCmd,
}

#[derive(Subcommand, Debug)]
pub enum EnvironmentsCmd {
    List,
    Create {
        #[arg(long)]
        data: String,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct SecretsArgs {
    #[command(subcommand)]
    pub cmd: SecretsCmd,
}

#[derive(Subcommand, Debug)]
pub enum SecretsCmd {
    List,
    Set { name: String, value: String },
    Delete { name: String },
}

#[derive(Args, Debug)]
pub struct UsageArgs {
    #[command(subcommand)]
    pub cmd: UsageCmd,
}

#[derive(Subcommand, Debug)]
pub enum UsageCmd {
    Summary {
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    Breakdown {
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct NotificationsArgs {
    #[command(subcommand)]
    pub cmd: NotificationsCmd,
}

#[derive(Subcommand, Debug)]
pub enum NotificationsCmd {
    List {
        #[arg(long)]
        limit: Option<u32>,
    },
    Read {
        id: String,
    },
    ReadAll,
}

#[derive(Args, Debug)]
pub struct ActivityArgs {
    #[command(subcommand)]
    pub cmd: ActivityCmd,
}

#[derive(Subcommand, Debug)]
pub enum ActivityCmd {
    List {
        #[arg(long)]
        limit: Option<u32>,
    },
}

#[derive(Args, Debug)]
pub struct PulseArgs {
    #[command(subcommand)]
    pub cmd: PulseCmd,
}

#[derive(Subcommand, Debug)]
pub enum PulseCmd {
    List {
        #[arg(long)]
        limit: Option<u32>,
    },
    Generate,
    Read {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct SearchArgs {
    #[command(subcommand)]
    pub cmd: SearchCmd,
}

#[derive(Subcommand, Debug)]
pub enum SearchCmd {
    Query {
        query: String,
        #[arg(long)]
        limit: Option<u32>,
    },
}

#[derive(Args, Debug)]
pub struct PromptsArgs {
    #[command(subcommand)]
    pub cmd: PromptsCmd,
}

#[derive(Subcommand, Debug)]
pub enum PromptsCmd {
    List,
    Create {
        title: String,
        body: String,
    },
    Update {
        id: String,
        #[arg(long)]
        data: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct ImportsArgs {
    #[command(subcommand)]
    pub cmd: ImportsCmd,
}

#[derive(Subcommand, Debug)]
pub enum ImportsCmd {
    Preview {
        source: String,
        #[arg(long)]
        payload: String,
    },
    Run {
        source: String,
        #[arg(long)]
        payload: String,
    },
    Scan {
        source: String,
        #[arg(long)]
        path: Option<String>,
    },
    ScanImport {
        source: String,
        #[arg(long)]
        keys: String,
    },
}

#[derive(Args, Debug)]
pub struct WorkspaceArgs {
    #[command(subcommand)]
    pub cmd: WorkspaceCmd,
}

#[derive(Subcommand, Debug)]
pub enum WorkspaceCmd {
    Config,
    Members,
    MemberUpdate {
        user_id: String,
        role: String,
    },
    MemberRemove {
        user_id: String,
    },
    Invitations,
    Invite {
        email: String,
        role: String,
    },
    RevokeInvitation {
        id: String,
    },
    AcceptInvitation {
        token: String,
    },
    Domains,
    DomainCreate {
        domain: String,
        #[arg(long)]
        role: Option<String>,
    },
    DomainVerify {
        id: String,
    },
    DomainDelete {
        id: String,
    },
    AuditWebhook,
    AuditWebhookUpdate {
        #[arg(long)]
        data: String,
    },
    AuditWebhookRotate,
    AuditWebhookTest,
    PolicyGet,
    PolicyUpdate {
        #[arg(long)]
        data: String,
    },
    Audit {
        #[arg(long)]
        limit: Option<u32>,
    },
    AuditExport {
        #[arg(long, default_value = "json")]
        format: String,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        action: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    ComplianceExport {
        #[arg(long, default_value = "jsonl")]
        format: String,
        #[arg(long)]
        q: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        user_id: Option<String>,
        #[arg(long)]
        session_id: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

#[derive(Args, Debug)]
pub struct ApiArgs {
    /// HTTP method: GET, POST, PUT, PATCH or DELETE.
    pub method: String,
    /// API path beginning with /.
    pub path: String,
    #[arg(long)]
    pub data: Option<String>,
    /// Query pairs as key=value.
    #[arg(long = "query")]
    pub query: Vec<String>,
    /// Print the raw text response instead of JSON.
    #[arg(long)]
    pub text: bool,
    /// Write the response to a file.
    #[arg(long)]
    pub output: Option<PathBuf>,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(error) = commands::run(cli).await {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}
