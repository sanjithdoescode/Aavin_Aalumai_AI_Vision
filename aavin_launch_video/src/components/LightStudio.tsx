import React from "react";
import { AbsoluteFill } from "remotion";

export const LightStudio: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  return (
    <AbsoluteFill
      style={{
        backgroundColor: "#FFFFFF",
        backgroundImage: `
          radial-gradient(circle at 50% 25%, rgba(0, 91, 172, 0.04) 0%, rgba(255, 255, 255, 0) 65%),
          radial-gradient(circle at 50% 90%, rgba(245, 245, 247, 0.8) 0%, rgba(255, 255, 255, 1) 100%)
        `,
        overflow: "hidden",
        fontFamily:
          '-apple-system, BlinkMacSystemFont, "SF Pro Display", "Segoe UI", Roboto, Helvetica, Arial, sans-serif',
      }}
    >
      {/* Subtle Apple-style ambient top light bar */}
      <div
        style={{
          position: "absolute",
          top: 0,
          left: "15%",
          right: "15%",
          height: 3,
          background: "linear-gradient(90deg, transparent, rgba(0, 91, 172, 0.25), transparent)",
        }}
      />
      {children}
    </AbsoluteFill>
  );
};
