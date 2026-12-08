import React from 'react';
import type { AgentConnector, McpTransportSpec } from '../../shared/ea-types.js';
import gitea from '../assets/mcp-brands/gitea.svg';
import github from '../assets/mcp-brands/github.svg';
import gitlab from '../assets/mcp-brands/gitlab.svg';
import notion from '../assets/mcp-brands/notion.svg';
import outlook from '../assets/mcp-brands/outlook.svg';
import postgres from '../assets/mcp-brands/postgresql.svg';
import slack from '../assets/mcp-brands/slack.svg';
import { Icon, type IconName } from './icons.js';

const logos = { gitea, github, gitlab, notion, outlook, postgres, slack };
type Brand = keyof typeof logos;

const packages: Readonly<Record<string, Brand>> = {
  '@modelcontextprotocol/server-github': 'github',
  '@modelcontextprotocol/server-gitlab': 'gitlab',
  '@modelcontextprotocol/server-slack': 'slack',
  '@modelcontextprotocol/server-postgres': 'postgres',
  '@notionhq/notion-mcp-server': 'notion',
  'github-mcp-server': 'github',
  'postgres-mcp': 'postgres',
};

const hosts: Readonly<Record<string, Brand>> = {
  'github.com': 'github',
  'githubcopilot.com': 'github',
  'gitlab.com': 'gitlab',
  'gitea.com': 'gitea',
  'notion.com': 'notion',
  'notion.so': 'notion',
  'outlook.com': 'outlook',
  'slack.com': 'slack',
};

function knownBrand(id?: string): Brand | undefined {
  const key = id?.trim().toLowerCase();
  if (key === 'postgresql') return 'postgres';
  return key && Object.hasOwn(logos, key) ? (key as Brand) : undefined;
}

function serviceBrand(
  server: Partial<AgentConnector['server']>,
  transport?: McpTransportSpec['transport'],
): Brand | undefined {
  const kind = transport ?? server.spec?.transport;
  if (kind === 'builtin_outlook') return 'outlook';
  if (kind === 'builtin_gitea') return 'gitea';
  const preset = knownBrand(server.preset_id);
  if (preset) return preset;
  if (server.spec?.transport === 'http') {
    try {
      const host = new URL(server.spec.url).hostname;
      const match = Object.keys(hosts).find(
        (domain) => host === domain || host.endsWith(`.${domain}`),
      );
      if (match) return hosts[match];
    } catch {
      // An incomplete draft can still be recognized by name.
    }
  }
  if (server.spec?.transport === 'stdio') {
    for (const value of [server.spec.command, ...server.spec.args]) {
      const id = value.replace(/@[^/@]+$/, '');
      if (Object.hasOwn(packages, id)) return packages[id];
    }
  }
  return knownBrand(server.name?.replace(/^mcp[-_ ]|[-_ ]mcp$/gi, ''));
}

export function McpServiceIcon({
  server,
  transport,
  fallback,
  size = 'lg',
}: {
  server: Partial<AgentConnector['server']>;
  transport?: McpTransportSpec['transport'];
  fallback: IconName;
  size?: 'md' | 'lg';
}) {
  const brand = serviceBrand(server, transport);
  if (!brand) return <Icon name={fallback} size={size} />;
  const pixels = size === 'lg' ? 20 : 16;
  return (
    <img
      className="sand-mcp-service-icon"
      data-brand={brand}
      src={logos[brand]}
      alt=""
      width={pixels}
      height={pixels}
    />
  );
}
