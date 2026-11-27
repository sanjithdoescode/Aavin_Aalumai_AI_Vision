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

export const Act3SKUs: React.FC = () => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();

  // Fast transitions:
  // Delite+ (0 - 150)
  // Gold+ (150 - 300)
  // Teamate+ (300 - 450)
  // All 3 Lineup (450 - 600)
  const activeIndex =
    frame < 150 ? 0 : frame < 300 ? 1 : frame < 450 ? 2 : 3;

  const spring1 = spring({ frame, fps, config: { damping: 12, stiffness: 120 } });
  const spring2 = spring({ frame: frame - 150, fps, config: { damping: 12, stiffness: 120 } });
  const spring3 = spring({ frame: frame - 300, fps, config: { damping: 12, stiffness: 120 } });

  const fadeOut = interpolate(frame, [570, 600], [1, 0], {
    extrapolateLeft: "clamp",
    extrapolateRight: "clamp",
  });

  return (
    <AbsoluteFill
      style={{
        justifyContent: "center",
        alignItems: "center",
        opacity: fadeOut,
      }}
    >
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          width: "90%",
          maxWidth: 1300,
        }}
      >
        <span
          style={{
            fontSize: 18,
            fontWeight: 800,
            letterSpacing: "0.2em",
            color: "#005BAC",
            textTransform: "uppercase",
            marginBottom: 10,
          }}
        >
          Flagship Product Intelligence
        </span>

        <h2
          style={{
            fontSize: 44,
            fontWeight: 800,
            color: "#1D1D1F",
            margin: "0 0 32px 0",
            letterSpacing: "-0.03em",
            textAlign: "center",
          }}
        >
          Multi-Variant Real-Time Recognition
        </h2>

        {/* 3-Column Studio Showcase */}
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "1fr 1fr 1fr",
            gap: 28,
            width: "100%",
          }}
        >
          {/* CARD 1: Aavin Delite+ */}
          <div
            style={{
              backgroundColor: "#FFFFFF",
              borderRadius: 24,
              padding: "28px 24px",
              boxShadow:
                activeIndex === 0 || activeIndex === 3
                  ? "0 24px 48px rgba(0, 91, 172, 0.14)"
                  : "0 8px 16px rgba(0, 0, 0, 0.04)",
              border:
                activeIndex === 0
                  ? "2px solid #005BAC"
                  : "1px solid rgba(0, 0, 0, 0.06)",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              transform: `scale(${
                activeIndex === 0 ? 1.04 : 0.98
              }) translateY(${(1 - spring1) * 15}px)`,
              transition: "all 0.25s ease",
            }}
          >
            <div
              style={{
                height: 190,
                display: "flex",
                justifyContent: "center",
                alignItems: "center",
                marginBottom: 16,
              }}
            >
              <Img
                src={staticFile("aavin_delite+.png")}
                style={{
                  maxHeight: "100%",
                  maxWidth: "100%",
                  objectFit: "contain",
                  filter: "drop-shadow(0 12px 24px rgba(0, 91, 172, 0.2))",
                }}
              />
            </div>

            <div
              style={{
                fontSize: 26,
                fontWeight: 800,
                color: "#005BAC",
                letterSpacing: "-0.02em",
              }}
            >
              Aavin Delite+
            </div>
            <div
              style={{
                fontSize: 15,
                fontWeight: 600,
                color: "#6E6E73",
                marginTop: 4,
              }}
            >
              Standard Toned Milk • 500ml
            </div>

            <div
              style={{
                marginTop: 16,
                padding: "6px 16px",
                borderRadius: 20,
                backgroundColor: "rgba(0, 91, 172, 0.08)",
                fontSize: 14,
                fontWeight: 700,
                color: "#005BAC",
              }}
            >
              24 Packets = 12.0L Crate
            </div>
          </div>

          {/* CARD 2: Aavin Gold+ */}
          <div
            style={{
              backgroundColor: "#FFFFFF",
              borderRadius: 24,
              padding: "28px 24px",
              boxShadow:
                activeIndex === 1 || activeIndex === 3
                  ? "0 24px 48px rgba(212, 160, 23, 0.2)"
                  : "0 8px 16px rgba(0, 0, 0, 0.04)",
              border:
                activeIndex === 1
                  ? "2px solid #D4A017"
                  : "1px solid rgba(0, 0, 0, 0.06)",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              transform: `scale(${
                activeIndex === 1 ? 1.04 : 0.98
              }) translateY(${(1 - Math.max(0, spring2)) * 15}px)`,
              transition: "all 0.25s ease",
            }}
          >
            <div
              style={{
                height: 190,
                display: "flex",
                justifyContent: "center",
                alignItems: "center",
                marginBottom: 16,
              }}
            >
              <Img
                src={staticFile("aavin_gold+.jpeg")}
                style={{
                  maxHeight: "100%",
                  maxWidth: "100%",
                  borderRadius: 14,
                  objectFit: "contain",
                  filter: "drop-shadow(0 12px 24px rgba(212, 160, 23, 0.25))",
                }}
              />
            </div>

            <div
              style={{
                fontSize: 26,
                fontWeight: 800,
                color: "#B38200",
                letterSpacing: "-0.02em",
              }}
            >
              Aavin Gold+
            </div>
            <div
              style={{
                fontSize: 15,
                fontWeight: 600,
                color: "#6E6E73",
                marginTop: 4,
              }}
            >
              Rich Special Milk • 500ml
            </div>

            <div
              style={{
                marginTop: 16,
                padding: "6px 16px",
                borderRadius: 20,
                backgroundColor: "rgba(212, 160, 23, 0.1)",
                fontSize: 14,
                fontWeight: 700,
                color: "#996F00",
              }}
            >
              24 Packets = 12.0L Crate
            </div>
          </div>

          {/* CARD 3: Aavin Teamate+ */}
          <div
            style={{
              backgroundColor: "#FFFFFF",
              borderRadius: 24,
              padding: "28px 24px",
              boxShadow:
                activeIndex === 2 || activeIndex === 3
                  ? "0 24px 48px rgba(217, 48, 37, 0.18)"
                  : "0 8px 16px rgba(0, 0, 0, 0.04)",
              border:
                activeIndex === 2
                  ? "2px solid #D93025"
                  : "1px solid rgba(0, 0, 0, 0.06)",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              transform: `scale(${
                activeIndex === 2 ? 1.04 : 0.98
              }) translateY(${(1 - Math.max(0, spring3)) * 15}px)`,
              transition: "all 0.25s ease",
            }}
          >
            <div
              style={{
                height: 190,
                display: "flex",
                justifyContent: "center",
                alignItems: "center",
                marginBottom: 16,
              }}
            >
              <Img
                src={staticFile("aavin_teamate+.jpg")}
                style={{
                  maxHeight: "100%",
                  maxWidth: "100%",
                  borderRadius: 14,
                  objectFit: "contain",
                  filter: "drop-shadow(0 12px 24px rgba(217, 48, 37, 0.2))",
                }}
              />
            </div>

            <div
              style={{
                fontSize: 26,
                fontWeight: 800,
                color: "#D93025",
                letterSpacing: "-0.02em",
              }}
            >
              Aavin Teamate+
            </div>
            <div
              style={{
                fontSize: 15,
                fontWeight: 600,
                color: "#6E6E73",
                marginTop: 4,
              }}
            >
              Full Cream Milk • 1000ml (1L)
            </div>

            <div
              style={{
                marginTop: 16,
                padding: "6px 16px",
                borderRadius: 20,
                backgroundColor: "rgba(217, 48, 37, 0.08)",
                fontSize: 14,
                fontWeight: 700,
                color: "#C5221F",
              }}
            >
              12 Packets = 12.0L Crate
            </div>
          </div>
        </div>
      </div>
    </AbsoluteFill>
  );
};
