import React from "react";
import { AbsoluteFill, interpolate, useCurrentFrame } from "remotion";

export const TestComp: React.FC = () => {
  const frame = useCurrentFrame();
  const opacity = interpolate(frame, [0, 30], [0, 1], {
    extrapolateRight: "clamp",
  });
  const scale = interpolate(frame, [0, 30], [0.8, 1], {
    extrapolateRight: "clamp",
  });

  return (
    <AbsoluteFill
      style={{
        backgroundColor: "#FFFFFF",
        justifyContent: "center",
        alignItems: "center",
        fontFamily: "sans-serif",
      }}
    >
      <div
        style={{
          opacity,
          transform: `scale(${scale})`,
          textAlign: "center",
        }}
      >
        <h1
          style={{
            fontSize: 72,
            fontWeight: 800,
            color: "#005BAC",
            margin: 0,
            letterSpacing: "-0.04em",
          }}
        >
          Aavin Aalumai
        </h1>
        <p
          style={{
            fontSize: 28,
            color: "#6E6E73",
            marginTop: 16,
            fontWeight: 500,
          }}
        >
          Efficiency Management System (EMS) • Madurai
        </p>
      </div>
    </AbsoluteFill>
  );
};
