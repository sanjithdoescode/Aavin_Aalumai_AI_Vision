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

export const Act1Scale: React.FC = () => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();

  // Snappy timing: 0-120 (Part 1), 120-270 (Part 2), 270-420 (Part 3)
  const logoSpring = spring({
    frame,
    fps,
    config: { damping: 12, stiffness: 120, mass: 0.5 },
  });
  const part1Opacity = interpolate(frame, [0, 15, 105, 120], [0, 1, 1, 0]);

  // Part 2: Blazing stats
  const part2Spring = spring({
    frame: frame - 120,
    fps,
    config: { damping: 14, stiffness: 110 },
  });
  const part2Opacity = interpolate(frame, [120, 135, 255, 270], [0, 1, 1, 0], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  });

  const litersCount = Math.floor(
    interpolate(frame, [130, 220], [0, 300000], {
      extrapolateLeft: "clamp",
      extrapolateRight: "clamp",
    })
  );
  const cratesCount = Math.floor(
    interpolate(frame, [140, 230], [0, 60000], {
      extrapolateLeft: "clamp",
      extrapolateRight: "clamp",
    })
  );

  // Part 3: The Challenge
  const part3Spring = spring({
    frame: frame - 270,
    fps,
    config: { damping: 14, stiffness: 120 },
  });
  const part3Opacity = interpolate(frame, [270, 285, 400, 420], [0, 1, 1, 0], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  });

  return (
    <AbsoluteFill style={{ justifyContent: "center", alignItems: "center" }}>
      {/* PART 1: Aavin Madurai Heritage */}
      {frame < 125 && (
        <div
          style={{
            opacity: part1Opacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            transform: `scale(${0.9 + 0.1 * logoSpring})`,
          }}
        >
          <div
            style={{
              width: 220,
              height: 120,
              display: "flex",
              justifyContent: "center",
              alignItems: "center",
              filter: "drop-shadow(0 12px 24px rgba(0, 91, 172, 0.15))",
              marginBottom: 28,
            }}
          >
            <Img
              src={staticFile("Aavin_dairy_logo.svg")}
              style={{ width: "100%", height: "auto" }}
            />
          </div>

          <span
            style={{
              fontSize: 20,
              fontWeight: 800,
              letterSpacing: "0.25em",
              color: "#005BAC",
              textTransform: "uppercase",
              marginBottom: 10,
            }}
          >
            Aavin Madurai
          </span>

          <h2
            style={{
              fontSize: 54,
              fontWeight: 900,
              color: "#1D1D1F",
              margin: 0,
              letterSpacing: "-0.03em",
              textAlign: "center",
            }}
          >
            Every Morning. Before Dawn.
          </h2>
        </div>
      )}

      {/* PART 2: Fast Scale Counters */}
      {frame >= 115 && frame < 275 && (
        <div
          style={{
            opacity: part2Opacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            maxWidth: 1200,
            width: "90%",
            transform: `scale(${0.92 + 0.08 * part2Spring})`,
          }}
        >
          <span
            style={{
              fontSize: 18,
              fontWeight: 800,
              letterSpacing: "0.2em",
              color: "#005BAC",
              textTransform: "uppercase",
              marginBottom: 12,
            }}
          >
            Madurai Packaging Lines
          </span>

          <h2
            style={{
              fontSize: 44,
              fontWeight: 800,
              color: "#1D1D1F",
              margin: "0 0 36px 0",
              letterSpacing: "-0.02em",
              textAlign: "center",
            }}
          >
            Operating at Industrial Velocity
          </h2>

          <div
            style={{
              display: "grid",
              gridTemplateColumns: "1fr 1fr",
              gap: 36,
              width: "100%",
            }}
          >
            <div
              style={{
                backgroundColor: "#FFFFFF",
                borderRadius: 24,
                padding: "36px 32px",
                boxShadow: "0 20px 40px rgba(0, 0, 0, 0.05)",
                border: "1px solid rgba(0, 0, 0, 0.06)",
                textAlign: "center",
              }}
            >
              <div
                style={{
                  fontSize: 68,
                  fontWeight: 900,
                  color: "#005BAC",
                  fontVariantNumeric: "tabular-nums",
                  letterSpacing: "-0.04em",
                }}
              >
                {litersCount.toLocaleString()}+
              </div>
              <div
                style={{
                  fontSize: 20,
                  fontWeight: 700,
                  color: "#1D1D1F",
                  marginTop: 6,
                }}
              >
                Liters Processed Daily
              </div>
            </div>

            <div
              style={{
                backgroundColor: "#FFFFFF",
                borderRadius: 24,
                padding: "36px 32px",
                boxShadow: "0 20px 40px rgba(0, 0, 0, 0.05)",
                border: "1px solid rgba(0, 0, 0, 0.06)",
                textAlign: "center",
              }}
            >
              <div
                style={{
                  fontSize: 68,
                  fontWeight: 900,
                  color: "#0071E3",
                  fontVariantNumeric: "tabular-nums",
                  letterSpacing: "-0.04em",
                }}
              >
                {cratesCount.toLocaleString()}+
              </div>
              <div
                style={{
                  fontSize: 20,
                  fontWeight: 700,
                  color: "#1D1D1F",
                  marginTop: 6,
                }}
              >
                Crates Audited & Dispatched
              </div>
            </div>
          </div>
        </div>
      )}

      {/* PART 3: The Challenge */}
      {frame >= 265 && (
        <div
          style={{
            opacity: part3Opacity,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            maxWidth: 1000,
            textAlign: "center",
            transform: `scale(${0.92 + 0.08 * part3Spring})`,
          }}
        >
          <div
            style={{
              padding: "6px 18px",
              borderRadius: 30,
              backgroundColor: "rgba(255, 149, 0, 0.12)",
              color: "#C96D00",
              fontWeight: 800,
              fontSize: 15,
              letterSpacing: "0.08em",
              textTransform: "uppercase",
              marginBottom: 16,
            }}
          >
            The Challenge
          </div>

          <h2
            style={{
              fontSize: 48,
              fontWeight: 800,
              color: "#1D1D1F",
              lineHeight: 1.2,
              letterSpacing: "-0.03em",
              margin: "0 0 20px 0",
            }}
          >
            Manual counting causes fatigue.
            <br />
            <span style={{ color: "#86868B" }}>
              Human eyes can miss packets at line speed.
            </span>
          </h2>

          <div
            style={{
              padding: "14px 32px",
              borderRadius: 30,
              backgroundColor: "#F5F5F7",
              border: "1.5px solid rgba(0, 91, 172, 0.2)",
              boxShadow: "0 10px 24px rgba(0, 0, 0, 0.04)",
            }}
          >
            <span
              style={{
                fontSize: 28,
                fontWeight: 800,
                color: "#005BAC",
                letterSpacing: "-0.02em",
              }}
            >
              What if counting was 100% automated?
            </span>
          </div>
        </div>
      )}
    </AbsoluteFill>
  );
};
