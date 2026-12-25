import { createElement, type ComponentType, type ReactNode } from 'react';
import { LazyMotion, type FeatureBundle } from 'motion/react';

let cachedFeatures: FeatureBundle | null = null;
let featuresPromise: Promise<FeatureBundle> | null = null;

export function loadMotionFeatures(): Promise<FeatureBundle> {
  if (cachedFeatures) return Promise.resolve(cachedFeatures);
  if (!featuresPromise) {
    featuresPromise = import('@/lib/motion-features').then((mod) => {
      cachedFeatures = mod.default;
      return mod.default;
    });
  }
  return featuresPromise;
}

export function MotionProvider({ children }: { children: ReactNode }) {
  return (
    <LazyMotion strict features={cachedFeatures ?? loadMotionFeatures}>
      {children}
    </LazyMotion>
  );
}

export function withMotion<P extends object>(Component: ComponentType<P>): ComponentType<P> {
  function WithMotion(props: P) {
    return createElement(MotionProvider, null, createElement(Component, props));
  }
  WithMotion.displayName = `WithMotion(${Component.displayName || Component.name || 'Component'})`;
  return WithMotion;
}
