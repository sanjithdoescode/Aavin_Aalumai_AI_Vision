import React from "react";
import {
  AbsoluteFill,
  interpolate,
  spring,
  staticFile,
  useCurrentFrame,
  useVideoConfig,
  Img,
} from "remotion";

export const Act4Services: React.FC = () => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();

  // Fast cuts:
  // Scene 1: Live Operations (0 - 200)
  // Scene 2: Quality Compliance (200 - 400)
  // Scene 3: Overhead Kiosk (400 - 600)

  const scene1Spring = spring({ frame, fps, config: { damping: 14, stiffness: 120 } });
  const scene1Opacity = interpolate(frame, [0, 15, 185, 200], [0, 1, 1, 0], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  });
  const scene1RotateX = interpolate(scene1Spring, [0, 1], [10, 0]);

  const scene2Frame = frame - 200;
  const scene2Spring = spring({ frame: scene2Frame, fps, config: { damping: 14, stiffness: 120 } });
  const scene2Opacity = interpolate(
    scene2Frame,
    [0, 15, 185, 200],
    [0, 1, 1, 0],
    { extrapolateLeft: "clamp", extrapolateRight: "clamp" }
  );
  const scene2RotateX = interpolate(scene2Spring, [0, 1], [10, 0]);

  const scene3Frame = frame - 400;
  const scene3Spring = spring({ frame: scene3Frame, fps, config: { damping: 14, stiffness: 120 } });
  const scene3Opacity = interpolate(
    scene3Frame,
    [0, 15, 185, 200],
    [0, 1, 1, 0],
    { extrapolateLeft: "clamp", extrapolateRight: "clamp" }
  );
  const scene3RotateX = interpolate(scene3Spring, [0, 1], [10, 0]);

  return (
    <AbsoluteFill
      style={{
        justifyContent: "center",
        alignItems: "center",
        perspective: 1200,
      }}
    >
      {/* SCENE 1: Live Conveyor Inspection */}
      {frame < 205 && (
        <div
          style={{
            opacity: scene1Opacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            width: "92%",
            maxWidth: 1350,
            transform: `rotateX(${scene1RotateX}deg)`,
          }}
        >
          <div
            style={{
              padding: "5px 16px",
              borderRadius: 30,
              backgroundColor: "rgba(0, 91, 172, 0.08)",
              color: "#005BAC",
              fontWeight: 800,
              fontSize: 14,
              letterSpacing: "0.15em",
              textTransform: "uppercase",
              marginBottom: 8,
            }}
          >
            Live Conveyor Vision
          </div>

          <h2
            style={{
              fontSize: 40,
              fontWeight: 800,
              color: "#1D1D1F",
              margin: "0 0 6px 0",
              letterSpacing: "-0.03em",
              textAlign: "center",
            }}
          >
            Real-Time Automated Packet Counting
          </h2>
          <p
            style={{
              fontSize: 18,
              fontWeight: 500,
              color: "#6E6E73",
              margin: "0 0 20px 0",
            }}
          >
            Continuous in-gate motion tracking across high-speed packing lines.
          </p>

          <div
            style={{
              width: "100%",
              borderRadius: 18,
              overflow: "hidden",
              boxShadow: "0 24px 60px rgba(0, 0, 0, 0.09)",
              border: "1px solid rgba(0, 0, 0, 0.08)",
              backgroundColor: "#FFFFFF",
            }}
          >
            <Img
              src={staticFile("live_operations.png")}
              style={{ width: "100%", height: "auto", display: "block" }}
            />
          </div>
        </div>
      )}

      {/* SCENE 2: Quality & Volume Compliance */}
      {frame >= 195 && frame < 405 && (
        <div
          style={{
            opacity: scene2Opacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            width: "92%",
            maxWidth: 1350,
            transform: `rotateX(${scene2RotateX}deg)`,
          }}
        >
          <div
            style={{
              padding: "5px 16px",
              borderRadius: 30,
              backgroundColor: "rgba(52, 199, 89, 0.12)",
              color: "#248A3D",
              fontWeight: 800,
              fontSize: 14,
              letterSpacing: "0.15em",
              textTransform: "uppercase",
              marginBottom: 8,
            }}
          >
            12.0L Standard Capacity Compliance
          </div>

          <h2
            style={{
              fontSize: 40,
              fontWeight: 800,
              color: "#1D1D1F",
              margin: "0 0 6px 0",
              letterSpacing: "-0.03em",
              textAlign: "center",
            }}
          >
            Instant PASS & Shortage Enforcement
          </h2>
          <p
            style={{
              fontSize: 18,
              fontWeight: 500,
              color: "#6E6E73",
              margin: "0 0 20px 0",
            }}
          >
            Zero room for shortages. 100% volume verification before dispatch.
          </p>

          <div
            style={{
              width: "100%",
              borderRadius: 18,
              overflow: "hidden",
              boxShadow: "0 24px 60px rgba(0, 0, 0, 0.09)",
              border: "1px solid rgba(0, 0, 0, 0.08)",
              backgroundColor: "#FFFFFF",
            }}
          >
            <Img
              src={staticFile("quality_compliance.png")}
              style={{ width: "100%", height: "auto", display: "block" }}
            />
          </div>
        </div>
      )}

      {/* SCENE 3: Overhead Kiosk */}
      {frame >= 395 && (
        <div
          style={{
            opacity: scene3Opacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            width: "92%",
            maxWidth: 1350,
            transform: `rotateX(${scene3RotateX}deg)`,
          }}
        >
          <div
            style={{
              padding: "5px 16px",
              borderRadius: 30,
              backgroundColor: "rgba(0, 113, 227, 0.1)",
              color: "#0071E3",
              fontWeight: 800,
              fontSize: 14,
              letterSpacing: "0.15em",
              textTransform: "uppercase",
              marginBottom: 8,
            }}
          >
            Shop-Floor Operator Experience
          </div>

          <h2
            style={{
              fontSize: 40,
              fontWeight: 800,
              color: "#1D1D1F",
              margin: "0 0 6px 0",
              letterSpacing: "-0.03em",
              textAlign: "center",
            }}
          >
            Overhead Heads-Up Kiosk Display
          </h2>
          <p
            style={{
              fontSize: 18,
              fontWeight: 500,
              color: "#6E6E73",
              margin: "0 0 20px 0",
            }}
          >
            High-contrast visual confirmation designed for factory floor visibility.
          </p>

          <div
            style={{
              width: "100%",
              borderRadius: 18,
              overflow: "hidden",
              boxShadow: "0 24px 60px rgba(0, 0, 0, 0.09)",
              border: "1px solid rgba(0, 0, 0, 0.08)",
              backgroundColor: "#FFFFFF",
            }}
          >
            <Img
              src={staticFile("conveyor_kiosk.png")}
              style={{ width: "100%", height: "auto", display: "block" }}
            />
          </div>
        </div>
      )}
    </AbsoluteFill>
  );
};
