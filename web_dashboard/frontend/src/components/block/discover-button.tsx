"use client";

import { ArrowRight } from "lucide-react";
import type { MouseEventHandler } from "react";
import { Button, ButtonLink } from "@/components/motion/button/base";
import { cn } from "@/lib/utils";
import "./discover-button.css";

export interface DiscoverButtonProps {
  label?: string;
  href?: string;
  onClick?: MouseEventHandler<HTMLButtonElement>;
  className?: string;
}

export function DiscoverButton({
  label = "Discover Components",
  href,
  onClick,
  className,
}: DiscoverButtonProps) {
  const buttonFace = (
    <>
      <span className="obsidian-discover-button__fill" aria-hidden="true" />
      <span className="obsidian-discover-button__icon" aria-hidden="true">
        <ArrowRight size={25} strokeWidth={2.25} />
      </span>
      <span className="obsidian-discover-button__text">{label}</span>
    </>
  );

  if (href) {
    return (
      <ButtonLink variant="ghost" size="md" className={cn("obsidian-discover-button", className)} href={href}>
        {buttonFace}
      </ButtonLink>
    );
  }

  return (
    <Button variant="ghost" size="md" className={cn("obsidian-discover-button", className)} onClick={onClick}>
      {buttonFace}
    </Button>
  );
}

export default DiscoverButton;
