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

export const Act2Reveal: React.FC = () => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();

  // Snappy spring entrance
  const logoSpring = spring({
    frame,
    fps,
    config: { damping: 12, stiffness: 120, mass: 0.5 },
  });

  const logoRotateX = interpolate(logoSpring, [0, 1], [20, 0]);
  const logoScale = interpolate(logoSpring, [0, 1], [0.85, 1]);
  const logoOpacity = interpolate(frame, [0, 12], [0, 1], {
    extrapolateRight: "clamp",
  });

  const textSpring = spring({
    frame: frame - 10,
    fps,
    config: { damping: 14, stiffness: 130 },
  });

  const badgeSpring = spring({
    frame: frame - 25,
    fps,
    config: { damping: 14, stiffness: 140 },
  });

  // Rapid pill cascade
  const pill1Spring = spring({ frame: frame - 40, fps });
  const pill2Spring = spring({ frame: frame - 55, fps });
  const pill3Spring = spring({ frame: frame - 70, fps });

  // Fade out towards frame 420
  const act2FadeOut = interpolate(frame, [380, 420], [1, 0], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  });

  return (
    <AbsoluteFill
      style={{
        justifyContent: "center",
        alignItems: "center",
        opacity: act2FadeOut,
      }}
    >
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          perspective: 1200,
          maxWidth: 1100,
          width: "90%",
        }}
      >
        {/* Official Aavin Aalumai Logo */}
        <div
          style={{
            transform: `rotateX(${logoRotateX}deg) scale(${logoScale})`,
            opacity: logoOpacity,
            width: 170,
            height: 170,
            borderRadius: 32,
            overflow: "hidden",
            boxShadow:
              "0 24px 48px rgba(0, 91, 172, 0.18), 0 8px 16px rgba(0, 0, 0, 0.05)",
            border: "2px solid rgba(255, 255, 255, 0.8)",
            marginBottom: 24,
            backgroundColor: "#FFFFFF",
          }}
        >
          <Img
            src={staticFile("aavin_aalumai_logo.jpg")}
            style={{ width: "100%", height: "100%", objectFit: "cover" }}
          />
        </div>

        {/* Brand Titles */}
        <div
          style={{
            opacity: Math.max(0, textSpring),
            transform: `translateY(${(1 - textSpring) * 20}px)`,
            textAlign: "center",
          }}
        >
          <span
            style={{
              fontSize: 18,
              fontWeight: 800,
              letterSpacing: "0.2em",
              color: "#005BAC",
              textTransform: "uppercase",
              display: "block",
              marginBottom: 4,
            }}
          >
            Introducing
          </span>

          <h1
            style={{
              fontSize: 68,
              fontWeight: 900,
              color: "#1D1D1F",
              margin: 0,
              letterSpacing: "-0.04em",
              lineHeight: 1.05,
            }}
          >
            Aavin Aalumai
          </h1>

          <div
            style={{
              fontSize: 30,
              fontWeight: 700,
              color: "#005BAC",
              marginTop: 4,
            }}
          >
            ஆவின் ஆளுமை
          </div>
        </div>

        {/* EMS Badge */}
        <div
          style={{
            opacity: Math.max(0, badgeSpring),
            transform: `translateY(${(1 - badgeSpring) * 15}px)`,
            marginTop: 18,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
          }}
        >
          <div
            style={{
              padding: "8px 24px",
              borderRadius: 30,
              backgroundColor: "rgba(0, 91, 172, 0.08)",
              border: "1.5px solid rgba(0, 91, 172, 0.2)",
              display: "inline-flex",
              alignItems: "center",
              gap: 10,
            }}
          >
            <span
              style={{
                fontSize: 16,
                fontWeight: 900,
                color: "#005BAC",
                letterSpacing: "0.1em",
              }}
            >
              EMS
            </span>
            <span style={{ color: "#86868B" }}>•</span>
            <span
              style={{
                fontSize: 16,
                fontWeight: 700,
                color: "#1D1D1F",
              }}
            >
              Efficiency Management System
            </span>
          </div>

          <p
            style={{
              fontSize: 20,
              fontWeight: 500,
              color: "#6E6E73",
              marginTop: 10,
              textAlign: "center",
            }}
          >
            Automated Computer Vision for Modern Dairy Production
          </p>
        </div>

        {/* Fast Action Pills */}
        <div
          style={{
            display: "flex",
            gap: 20,
            marginTop: 30,
            justifyContent: "center",
            flexWrap: "wrap",
          }}
        >
          <div
            style={{
              opacity: Math.max(0, pill1Spring),
              transform: `scale(${0.85 + 0.15 * pill1Spring})`,
              backgroundColor: "#FFFFFF",
              padding: "12px 22px",
              borderRadius: 18,
              boxShadow: "0 8px 20px rgba(0, 0, 0, 0.04)",
              border: "1px solid rgba(0, 0, 0, 0.06)",
              fontSize: 16,
              fontWeight: 700,
              color: "#1D1D1F",
              display: "flex",
              alignItems: "center",
              gap: 8,
            }}
          >
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: "50%",
                backgroundColor: "#34C759",
              }}
            />
            100% Automated Counting
          </div>

          <div
            style={{
              opacity: Math.max(0, pill2Spring),
              transform: `scale(${0.85 + 0.15 * pill2Spring})`,
              backgroundColor: "#FFFFFF",
              padding: "12px 22px",
              borderRadius: 18,
              boxShadow: "0 8px 20px rgba(0, 0, 0, 0.04)",
              border: "1px solid rgba(0, 0, 0, 0.06)",
              fontSize: 16,
              fontWeight: 700,
              color: "#1D1D1F",
              display: "flex",
              alignItems: "center",
              gap: 8,
            }}
          >
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: "50%",
                backgroundColor: "#0071E3",
              }}
            />
            Zero Conveyor Line Delay
          </div>

          <div
            style={{
              opacity: Math.max(0, pill3Spring),
              transform: `scale(${0.85 + 0.15 * pill3Spring})`,
              backgroundColor: "#FFFFFF",
              padding: "12px 22px",
              borderRadius: 18,
              boxShadow: "0 8px 20px rgba(0, 0, 0, 0.04)",
              border: "1px solid rgba(0, 0, 0, 0.06)",
              fontSize: 16,
              fontWeight: 700,
              color: "#1D1D1F",
              display: "flex",
              alignItems: "center",
              gap: 8,
            }}
          >
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: "50%",
                backgroundColor: "#FF9500",
              }}
            />
            Eliminates Crate Shortages
          </div>
        </div>
      </div>
    </AbsoluteFill>
  );
};
