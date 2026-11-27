import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile } from "remotion";
import { LightStudio } from "./components/LightStudio";
import { Act1Scale } from "./components/Act1Scale";
import { Act2Reveal } from "./components/Act2Reveal";
import { Act3SKUs } from "./components/Act3SKUs";
import { Act4Services } from "./components/Act4Services";
import { Act5Lockup } from "./components/Act5Lockup";

export const AavinAalumaiLaunch: React.FC = () => {
  return (
    <LightStudio>
      {/* 40-Second Fast-Paced Master Instrumental Soundtrack */}
      <Audio
        src={staticFile("audio/aavin_instrumental_soundtrack.mp3")}
        volume={1.0}
      />

      {/* ACT 1: Fast Hook & High Velocity (0:00 - 0:07) */}
      <Sequence from={0} durationInFrames={420}>
        <Act1Scale />
      </Sequence>

      {/* ACT 2: Hero Reveal — Aavin Aalumai EMS (0:07 - 0:14) */}
      <Sequence from={420} durationInFrames={420}>
        <Act2Reveal />
      </Sequence>

      {/* ACT 3: Flagship SKUs — Delite+, Gold+, Teamate+ (0:14 - 0:24) */}
      <Sequence from={840} durationInFrames={600}>
        <Act3SKUs />
      </Sequence>

      {/* ACT 4: Service in Action — Live, Compliance, Kiosk (0:24 - 0:34) */}
      <Sequence from={1440} durationInFrames={600}>
        <Act4Services />
      </Sequence>

      {/* ACT 5: Shift Audit & Final Official Lockup (0:34 - 0:40) */}
      <Sequence from={2040} durationInFrames={360}>
        <Act5Lockup />
      </Sequence>
    </LightStudio>
  );
};
