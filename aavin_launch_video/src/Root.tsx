import React from "react";
import { Composition } from "remotion";
import { AavinAalumaiLaunch } from "./AavinAalumaiLaunch";

export const Root: React.FC = () => {
  return (
    <>
      {/* 40-Second Fast-Paced Master 16:9 Video */}
      <Composition
        id="AavinAalumaiLaunch"
        component={AavinAalumaiLaunch}
        durationInFrames={2400} // 40 seconds @ 60 FPS
        fps={60}
        width={1920}
        height={1080}
      />
    </>
  );
};
