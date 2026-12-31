export const milkVariants = [
  {
    id: 'red_1000', name: 'Aavin TeaMate 1000ml', targetPkts: 12,
    tagColor: 'border-rose-200 bg-rose-50 text-rose-800',
    fill: 'bg-red-600', ring: 'stroke-red-600',
  },
  {
    id: 'red_500', name: 'Aavin TeaMate 500ml', targetPkts: 24,
    tagColor: 'border-orange-200 bg-orange-50 text-orange-800',
    fill: 'bg-red-500', ring: 'stroke-red-500',
  },
  {
    id: 'blue_500', name: 'Aavin Delite 500ml', targetPkts: 24,
    tagColor: 'border-blue-200 bg-blue-50 text-blue-800',
    fill: 'bg-blue-700', ring: 'stroke-blue-700',
  },
  {
    id: 'blue_200', name: 'Aavin Delite 200ml', targetPkts: 60,
    tagColor: 'border-sky-200 bg-sky-50 text-sky-800',
    fill: 'bg-blue-500', ring: 'stroke-blue-500',
  },
  {
    id: 'gold_500', name: 'Aavin Gold 500ml', targetPkts: 24,
    tagColor: 'border-amber-200 bg-amber-50 text-amber-800',
    fill: 'bg-amber-500', ring: 'stroke-amber-500',
  },
];

export function milkVariantName(id: string) {
  return milkVariants.find((variant) => variant.id === id)?.name ?? id.replaceAll('_', ' ');
}

export function milkVariantColors(id: string) {
  const variant = milkVariants.find((v) => v.id === id);
  return {
    fill: variant?.fill ?? 'bg-blue-700',
    ring: variant?.ring ?? 'stroke-blue-700',
  };
}
