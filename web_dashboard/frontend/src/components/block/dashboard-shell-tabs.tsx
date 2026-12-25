/*! ObsidianUI · Copyright (c) 2026 ObsidianUI · /licenses/obsidian-ui.txt */
"use client";

import * as TabsPrimitive from "@radix-ui/react-tabs";
import { useContext, type ReactNode } from "react";
import { HoverHighlightContext, HoverHighlightList, type DashboardShellTab } from "@/components/block/dashboard-shell";

type ShellTabProps = { item: DashboardShellTab; isActive: boolean };

function ShellTab({ item, isActive }: ShellTabProps) {
  const highlight = useContext(HoverHighlightContext);

  return (
    <TabsPrimitive.Trigger
      value={item.value}
      onPointerEnter={(event) => {
        if (event.pointerType !== "touch") highlight?.show(event.currentTarget);
      }}
      className="group relative grid h-7 cursor-pointer select-none place-items-center rounded-md px-2.5 text-xs leading-none text-(--obsidian-dashboard-shell-text-subtle) outline-none transition-[color,scale] duration-200 ease-[cubic-bezier(0.25,1,0.5,1)] hover:text-(--obsidian-dashboard-shell-foreground) focus-visible:ring-2 focus-visible:ring-(--obsidian-dashboard-shell-ring) active:scale-[0.97] active:duration-75 data-[state=active]:text-(--obsidian-dashboard-shell-foreground)"
    >
      {isActive && (
        <span
          aria-hidden
          className="absolute inset-0 rounded-md bg-(--obsidian-dashboard-shell-muted) shadow-(--obsidian-dashboard-shell-control-shadow)"
        />
      )}
      {/* The hidden bold copy reserves the active width so the row never shifts. */}
      <span aria-hidden className="invisible relative col-start-1 row-start-1 font-medium">
        {item.label}
      </span>
      <span className="relative col-start-1 row-start-1 group-data-[state=active]:font-medium">{item.label}</span>
    </TabsPrimitive.Trigger>
  );
}

export type DashboardShellTabsProps = {
  tabs: DashboardShellTab[];
  activeTab: string;
  onTabChange: (value: string) => void;
  titleId: string;
  renderHeader: (tabList?: ReactNode) => ReactNode;
  body: ReactNode;
};

export function DashboardShellTabs({ tabs, activeTab, onTabChange, titleId, renderHeader, body }: DashboardShellTabsProps) {
  return (
    <TabsPrimitive.Root value={activeTab} onValueChange={onTabChange} className="flex min-h-0 flex-1 flex-col">
      {renderHeader(
        <TabsPrimitive.List aria-labelledby={titleId} className="border-b border-(--obsidian-dashboard-shell-border) px-3 pb-2.5">
          <HoverHighlightList className="flex flex-wrap items-center gap-1" highlightClassName="rounded-md bg-(--obsidian-dashboard-shell-hover)">
            {tabs.map((item) => (
              <ShellTab key={item.value} item={item} isActive={item.value === activeTab} />
            ))}
          </HoverHighlightList>
        </TabsPrimitive.List>,
      )}
      <TabsPrimitive.Content value={activeTab} className="flex min-h-0 flex-1 flex-col outline-none">
        {body}
      </TabsPrimitive.Content>
    </TabsPrimitive.Root>
  );
}

export default DashboardShellTabs;
