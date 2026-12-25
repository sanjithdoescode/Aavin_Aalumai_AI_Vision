"use client";
// beui.dev/components/motion/button/base

import {
  forwardRef,
  type ComponentPropsWithoutRef,
  type CSSProperties,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { useSound } from "@/lib/sound";
import { pressSound } from "@/lib/sounds/press";
import { cn } from "@/lib/utils";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "outline";
export type ButtonSize = "sm" | "md" | "lg" | "icon";

export interface ButtonProps extends Omit<
  ComponentPropsWithoutRef<"button">,
  "children"
> {
  /** Visual style: filled, card, ghost or outline. Default: "primary" */
  variant?: ButtonVariant;
  /** Height and padding; "icon" is a square icon-only button. Default: "md" */
  size?: ButtonSize;
  /** Scale while pressed. Default 0.97: subtle, so the press reads as feedback, not a squash. */
  pressScale?: number;
  /** Spawn a Material-style ripple from the press point. Off by default. */
  ripple?: boolean;
  /** Play a soft press sound. Off by default; a `SoundProvider` can mute it app-wide. */
  sound?: boolean;
  children?: ReactNode;
}

export interface ButtonLinkProps extends Omit<
  ComponentPropsWithoutRef<"a">,
  "children"
> {
  /** Visual style: filled, card, ghost or outline. Default: "primary" */
  variant?: ButtonVariant;
  /** Height and padding; "icon" is a square icon-only link. Default: "md" */
  size?: ButtonSize;
  /** Scale while pressed. Default 0.97. */
  pressScale?: number;
  children?: ReactNode;
}

type Ripple = { id: number; x: number; y: number; size: number };

const VARIANT_CLASS: Record<ButtonVariant, string> = {
  primary: "bg-primary text-primary-foreground hover:bg-primary/90",
  secondary: "border border-border bg-card text-foreground hover:border-border",
  ghost: "text-muted-foreground hover:text-foreground hover:bg-muted/60",
  outline:
    "border border-border bg-transparent text-foreground hover:bg-muted/60",
};

const SIZE_CLASS: Record<ButtonSize, string> = {
  sm: "h-8 px-3 text-xs gap-1.5 rounded-full",
  md: "h-10 px-5 text-sm gap-2 rounded-full",
  lg: "h-12 px-6 text-base gap-2 rounded-full",
  icon: "h-8 w-8 rounded-full",
};

const PRESS_CLASS =
  "transition-[color,background-color,border-color,transform] duration-150 ease-[cubic-bezier(0.16,1,0.3,1)] active:scale-[var(--btn-press-scale,0.97)] motion-reduce:transition-none motion-reduce:active:scale-100";

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(
  function Button(
    {
      variant = "primary",
      size = "md",
      pressScale = 0.97,
      ripple = false,
      sound = false,
      className,
      style,
      children,
      onPointerDown,
      onClick,
      type = "button",
      ...rest
    },
    ref,
  ) {
    const [ripples, setRipples] = useState<Ripple[]>([]);
    const nextId = useRef(0);
    const timersRef = useRef<number[]>([]);
    const play = useSound(pressSound, { enabled: sound });

    useEffect(() => {
      return () => {
        for (const timer of timersRef.current) {
          window.clearTimeout(timer);
        }
        timersRef.current = [];
      };
    }, []);

    const handleClick = useCallback(
      (event: MouseEvent<HTMLButtonElement>) => {
        // `detail` is 0 for a click the keyboard made; a pointer press already sounded.
        if (event.detail === 0) play();
        onClick?.(event);
      },
      [play, onClick],
    );

    const handlePointerDown = useCallback(
      (event: PointerEvent<HTMLButtonElement>) => {
        play();
        if (ripple && !prefersReducedMotion()) {
          const rect = event.currentTarget.getBoundingClientRect();
          const rippleSize = Math.max(rect.width, rect.height) * 2;
          const id = nextId.current++;
          setRipples((prev) => [
            ...prev,
            {
              id,
              x: event.clientX - rect.left,
              y: event.clientY - rect.top,
              size: rippleSize,
            },
          ]);
          const timer = window.setTimeout(() => {
            setRipples((prev) => prev.filter((item) => item.id !== id));
          }, 800);
          timersRef.current.push(timer);
        }
        onPointerDown?.(event);
      },
      [ripple, onPointerDown, play],
    );

    const mergedStyle: CSSProperties =
      pressScale !== 0.97
        ? ({ ...style, "--btn-press-scale": String(pressScale) } as CSSProperties)
        : (style ?? {});

    return (
      // Hover changes colour only: a hover scale blurs the label, and buttons
      // are hovered far too often for movement to earn its place.
      <button
        ref={ref}
        type={type}
        onPointerDown={handlePointerDown}
        onClick={handleClick}
        style={mergedStyle}
        className={cn(
          "inline-flex items-center justify-center font-medium select-none",
          PRESS_CLASS,
          "disabled:pointer-events-none disabled:opacity-50",
          ripple && "relative overflow-hidden",
          VARIANT_CLASS[variant],
          SIZE_CLASS[size],
          className,
        )}
        {...rest}
      >
        {ripple && ripples.length > 0 ? (
          <span className="pointer-events-none absolute inset-0 overflow-hidden rounded-[inherit]">
            {ripples.map((r) => (
              <span
                key={r.id}
                className="absolute rounded-full bg-current opacity-0 motion-reduce:hidden"
                style={{
                  left: r.x,
                  top: r.y,
                  width: r.size,
                  height: r.size,
                  transform: "translate(-50%, -50%) scale(1)",
                  animation: "ping 800ms cubic-bezier(0.16, 1, 0.3, 1) forwards",
                }}
              />
            ))}
          </span>
        ) : null}
        {children}
      </button>
    );
  },
);

export const ButtonLink = forwardRef<HTMLAnchorElement, ButtonLinkProps>(
  function ButtonLink(
    {
      variant = "primary",
      size = "md",
      pressScale = 0.97,
      className,
      style,
      children,
      ...rest
    },
    ref,
  ) {
    const mergedStyle: CSSProperties =
      pressScale !== 0.97
        ? ({ ...style, "--btn-press-scale": String(pressScale) } as CSSProperties)
        : (style ?? {});

    return (
      <a
        ref={ref}
        style={mergedStyle}
        className={cn(
          "inline-flex items-center justify-center font-medium select-none",
          PRESS_CLASS,
          VARIANT_CLASS[variant],
          SIZE_CLASS[size],
          className,
        )}
        {...rest}
      >
        {children}
      </a>
    );
  },
);
