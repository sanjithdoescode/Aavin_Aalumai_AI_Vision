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

export const Act5Lockup: React.FC = () => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();

  // Fast final act (360 frames / 6.0s total):
  // Sub-scene 1: Audit Log (0 - 130) -> 34.0s to 36.16s
  // Sub-scene 2: Punchline Words (120 - 230) -> 36.0s to 37.83s
  // Sub-scene 3: Final Brand Lockup (220 - 360) -> 37.66s to 40.0s

  const auditSpring = spring({ frame, fps, config: { damping: 14, stiffness: 120 } });
  const auditOpacity = interpolate(frame, [0, 12, 115, 130], [0, 1, 1, 0], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  });
  const auditRotateX = interpolate(auditSpring, [0, 1], [10, 0]);

  // Sub-scene 2: Punchline Words (120 - 230)
  const punchFrame = frame - 120;
  const punchOpacity = interpolate(punchFrame, [0, 12, 95, 110], [0, 1, 1, 0], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  });
  const p1Spring = spring({ frame: punchFrame, fps, config: { damping: 12, stiffness: 140 } });
  const p2Spring = spring({ frame: punchFrame - 15, fps, config: { damping: 12, stiffness: 140 } });
  const p3Spring = spring({ frame: punchFrame - 30, fps, config: { damping: 12, stiffness: 140 } });

  // Sub-scene 3: Final Brand Lockup (220 - 360)
  const lockupFrame = frame - 220;
  const lockupSpring = spring({
    frame: lockupFrame,
    fps,
    config: { damping: 14, stiffness: 100 },
  });
  const lockupOpacity = interpolate(
    lockupFrame,
    [0, 15, 130, 140],
    [0, 1, 1, 0],
    { extrapolateLeft: "clamp", extrapolateRight: "clamp" }
  );

  return (
    <AbsoluteFill
      style={{
        justifyContent: "center",
        alignItems: "center",
        perspective: 1200,
      }}
    >
      {/* 1. Shift Audit Trail */}
      {frame < 135 && (
        <div
          style={{
            opacity: auditOpacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            width: "92%",
            maxWidth: 1350,
            transform: `rotateX(${auditRotateX}deg)`,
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
            Digital Accountability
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
            100% Shift Audit Trail & Vehicle Dispatch
          </h2>
          <p
            style={{
              fontSize: 18,
              fontWeight: 500,
              color: "#6E6E73",
              margin: "0 0 20px 0",
            }}
          >
            Automated logging linked directly to Madurai delivery vehicle routes.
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
              src={staticFile("audit_log.png")}
              style={{ width: "100%", height: "auto", display: "block" }}
            />
          </div>
        </div>
      )}

      {/* 2. Punchline Statements */}
      {frame >= 115 && frame < 235 && (
        <div
          style={{
            opacity: punchOpacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            textAlign: "center",
          }}
        >
          <div
            style={{
              fontSize: 48,
              fontWeight: 900,
              color: "#005BAC",
              letterSpacing: "-0.03em",
              opacity: Math.max(0, p1Spring),
              transform: `scale(${0.9 + 0.1 * p1Spring})`,
              marginBottom: 14,
            }}
          >
            ZERO MANUAL FATIGUE.
          </div>
          <div
            style={{
              fontSize: 48,
              fontWeight: 900,
              color: "#34C759",
              letterSpacing: "-0.03em",
              opacity: Math.max(0, p2Spring),
              transform: `scale(${0.9 + 0.1 * p2Spring})`,
              marginBottom: 14,
            }}
          >
            ZERO CRATE SHORTAGES.
          </div>
          <div
            style={{
              fontSize: 56,
              fontWeight: 900,
              color: "#1D1D1F",
              letterSpacing: "-0.04em",
              opacity: Math.max(0, p3Spring),
              transform: `scale(${0.9 + 0.1 * p3Spring})`,
            }}
          >
            MAXIMUM PLANT EFFICIENCY.
          </div>
        </div>
      )}

      {/* 3. Final Official Lockup */}
      {frame >= 215 && (
        <div
          style={{
            opacity: lockupOpacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            textAlign: "center",
            transform: `scale(${0.92 + 0.08 * lockupSpring})`,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 40,
              marginBottom: 28,
            }}
          >
            <div
              style={{
                width: 160,
                height: 90,
                display: "flex",
                justifyContent: "center",
                alignItems: "center",
                filter: "drop-shadow(0 12px 24px rgba(0, 91, 172, 0.15))",
              }}
            >
              <Img
                src={staticFile("Aavin_dairy_logo.svg")}
                style={{ width: "100%", height: "auto" }}
              />
            </div>

            <div
              style={{
                width: 1.5,
                height: 60,
                backgroundColor: "rgba(0, 0, 0, 0.12)",
              }}
            />

            <div
              style={{
                width: 95,
                height: 95,
                borderRadius: 22,
                overflow: "hidden",
                boxShadow: "0 14px 32px rgba(0, 91, 172, 0.18)",
                border: "2px solid #FFFFFF",
              }}
            >
              <Img
                src={staticFile("aavin_aalumai_logo.jpg")}
                style={{ width: "100%", height: "100%", objectFit: "cover" }}
              />
            </div>
          </div>

          <h1
            style={{
              fontSize: 64,
              fontWeight: 900,
              color: "#1D1D1F",
              margin: 0,
              letterSpacing: "-0.04em",
            }}
          >
            Aavin Aalumai
          </h1>

          <div
            style={{
              fontSize: 24,
              fontWeight: 700,
              color: "#005BAC",
              marginTop: 8,
              letterSpacing: "-0.01em",
            }}
          >
            Efficiency Management System (EMS)
          </div>

          <div
            style={{
              marginTop: 22,
              padding: "8px 22px",
              borderRadius: 30,
              backgroundColor: "#F5F5F7",
              border: "1px solid rgba(0, 0, 0, 0.06)",
              fontSize: 16,
              fontWeight: 600,
              color: "#6E6E73",
            }}
          >
            Built for Aavin Madurai • Government of Tamil Nadu (TCMPF)
          </div>
        </div>
      )}
    </AbsoluteFill>
  );
};
