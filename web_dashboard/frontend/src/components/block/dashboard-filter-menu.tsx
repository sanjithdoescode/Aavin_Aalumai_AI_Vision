/*! ObsidianUI · Copyright (c) 2026 ObsidianUI · /licenses/obsidian-ui.txt */
"use client";

import * as DropdownMenuPrimitive from "@radix-ui/react-dropdown-menu";
import { Check, ChevronDown, ListFilter } from "lucide-react";
import { Button } from "@/components/motion/button/base";
import { cn } from "@/lib/utils";

export type DashboardFilterOption = { value: string; label: string };

export type DashboardFilterMenuProps = {
  /** Shown before the current value and as the menu heading, such as "Sort by". */
  label?: string;
  value: string;
  options: DashboardFilterOption[];
  onValueChange: (value: string) => void;
  align?: "start" | "end";
  className?: string;
};

export function DashboardFilterMenu({ label, value, options, onValueChange, align = "start", className }: DashboardFilterMenuProps) {
  const currentLabel = options.find((option) => option.value === value)?.label ?? value;

  return (
    <DropdownMenuPrimitive.Root modal={false}>
      <DropdownMenuPrimitive.Trigger asChild>
        <Button variant="secondary" className={cn("filter-trigger", className)} aria-label={label ? `${label}: ${currentLabel}` : undefined}>
          <ListFilter size={16} aria-hidden="true" />
          {label && <span>{label}</span>}
          {currentLabel}
          <ChevronDown size={15} aria-hidden="true" />
        </Button>
      </DropdownMenuPrimitive.Trigger>
      <DropdownMenuPrimitive.Portal>
        <div role="region" aria-label={label ? `${label} filter` : "Filters"}>
          <DropdownMenuPrimitive.Content align={align} sideOffset={6} collisionPadding={8} className="filter-options">
            {label && <DropdownMenuPrimitive.Label className="eyebrow">{label}</DropdownMenuPrimitive.Label>}
            <DropdownMenuPrimitive.RadioGroup value={value} onValueChange={onValueChange}>
              {options.map((option) => (
                <DropdownMenuPrimitive.RadioItem key={option.value} value={option.value}>
                  {option.label}
                  <DropdownMenuPrimitive.ItemIndicator><Check size={16} aria-hidden="true" /></DropdownMenuPrimitive.ItemIndicator>
                </DropdownMenuPrimitive.RadioItem>
              ))}
            </DropdownMenuPrimitive.RadioGroup>
          </DropdownMenuPrimitive.Content>
        </div>
      </DropdownMenuPrimitive.Portal>
    </DropdownMenuPrimitive.Root>
  );
}
