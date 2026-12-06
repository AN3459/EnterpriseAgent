use serde::Serialize;

#[derive(Serialize)]
pub struct McpPresetTemplate {
    id: &'static str,
    icon: &'static str,
    audience: &'static str,
    transport: &'static str,
    title_key: &'static str,
    personal_title_key: Option<&'static str>,
    description_key: &'static str,
    fields: Vec<PresetField>,
    command: Option<&'static str>,
    args: &'static [&'static str],
    url: Option<&'static str>,
}

#[derive(Serialize)]
struct PresetField {
    name: &'static str,
    label_key: &'static str,
    secret: bool,
    required: bool,
    default: Option<&'static str>,
}

fn field(
    name: &'static str,
    label_key: &'static str,
    secret: bool,
    required: bool,
    default: Option<&'static str>,
) -> PresetField {
    PresetField {
        name,
        label_key,
        secret,
        required,
        default,
    }
}

pub fn presets() -> Vec<McpPresetTemplate> {
    let preset = |id, icon, transport, title_key, description_key, fields, command, args, url| {
        McpPresetTemplate {
            id,
            icon,
            audience: "both",
            transport,
            title_key,
            description_key,
            fields,
            command,
            args,
            url,
            personal_title_key: None,
        }
    };
    vec![
        McpPresetTemplate {
            personal_title_key: Some("connectors.outlookPersonal"),
            ..preset(
                "outlook",
                "mail",
                "builtin_outlook",
                "connectors.outlookTeam",
                "connectors.outlookDescription",
                vec![
                    field(
                        "tenant_id",
                        "connectors.tenant",
                        false,
                        true,
                        Some("common"),
                    ),
                    field("client_id", "connectors.clientId", false, true, None),
                    field("client_secret", "connectors.clientSecret", true, true, None),
                    field("mailbox_email", "connectors.mailbox", false, true, None),
                ],
                None,
                &[],
                None,
            )
        },
        preset(
            "gitea",
            "git-branch",
            "builtin_gitea",
            "connectors.gitea",
            "connectors.giteaDescription",
            vec![
                field("base_url", "connectors.giteaUrl", false, true, None),
                field("access_token", "connectors.token", true, true, None),
                field(
                    "default_owner",
                    "connectors.defaultOwner",
                    false,
                    false,
                    None,
                ),
            ],
            None,
            &[],
            None,
        ),
        preset(
            "filesystem",
            "folder",
            "stdio",
            "connectors.filesystem",
            "connectors.filesystemDescription",
            vec![field(
                "directory",
                "connectors.directory",
                false,
                true,
                None,
            )],
            Some("npx"),
            &[
                "-y",
                "@modelcontextprotocol/server-filesystem",
                "{directory}",
            ],
            None,
        ),
        preset(
            "fetch",
            "globe",
            "stdio",
            "connectors.fetch",
            "connectors.fetchDescription",
            vec![],
            Some("uvx"),
            &["mcp-server-fetch"],
            None,
        ),
        preset(
            "github",
            "git-branch",
            "stdio",
            "connectors.github",
            "connectors.githubDescription",
            vec![field(
                "GITHUB_PERSONAL_ACCESS_TOKEN",
                "connectors.token",
                true,
                true,
                None,
            )],
            Some("npx"),
            &["-y", "@modelcontextprotocol/server-github"],
            None,
        ),
        preset(
            "gitlab",
            "git-branch",
            "stdio",
            "connectors.gitlab",
            "connectors.gitlabDescription",
            vec![
                field(
                    "GITLAB_PERSONAL_ACCESS_TOKEN",
                    "connectors.token",
                    true,
                    true,
                    None,
                ),
                field(
                    "GITLAB_API_URL",
                    "connectors.apiUrl",
                    false,
                    true,
                    Some("https://gitlab.com/api/v4"),
                ),
            ],
            Some("npx"),
            &["-y", "@modelcontextprotocol/server-gitlab"],
            None,
        ),
        preset(
            "postgres",
            "database",
            "stdio",
            "connectors.postgres",
            "connectors.postgresDescription",
            vec![field(
                "DATABASE_URL",
                "connectors.databaseUrl",
                true,
                true,
                None,
            )],
            Some("uvx"),
            &["postgres-mcp", "--access-mode=restricted"],
            None,
        ),
        preset(
            "slack",
            "message-square",
            "stdio",
            "connectors.slack",
            "connectors.slackDescription",
            vec![
                field("SLACK_BOT_TOKEN", "connectors.token", true, true, None),
                field("SLACK_TEAM_ID", "connectors.workspaceId", false, true, None),
            ],
            Some("npx"),
            &["-y", "@modelcontextprotocol/server-slack"],
            None,
        ),
        preset(
            "notion",
            "file-text",
            "stdio",
            "connectors.notion",
            "connectors.notionDescription",
            vec![field("NOTION_TOKEN", "connectors.token", true, true, None)],
            Some("npx"),
            &["-y", "@notionhq/notion-mcp-server"],
            None,
        ),
        preset(
            "custom_http",
            "globe",
            "http",
            "connectors.customHttp",
            "connectors.customHttpDescription",
            vec![],
            None,
            &[],
            None,
        ),
        preset(
            "custom_stdio",
            "terminal",
            "stdio",
            "connectors.customStdio",
            "connectors.customStdioDescription",
            vec![],
            None,
            &[],
            None,
        ),
    ]
}
