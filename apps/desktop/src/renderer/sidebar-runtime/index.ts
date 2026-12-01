import type { BotConfigurationTab } from '../../shared/link-registry/index.js';
import { createNamedStore } from '../reactive-store/index.js';

export interface SidebarUiState {
  isCollapsed: boolean;
  infoPaneOpen: boolean;
  infoTab: BotConfigurationTab;
  pinnedAgentIds: string[];
}

export function createSidebarUiStore(initial: Partial<SidebarUiState> = {}) {
  return createNamedStore<SidebarUiState>(
    {
      isCollapsed: initial.isCollapsed ?? false,
      infoPaneOpen: initial.infoPaneOpen ?? true,
      infoTab: initial.infoTab ?? 'overview',
      pinnedAgentIds: initial.pinnedAgentIds ?? [],
    },
    'sidebar-ui',
  );
}
