export const milkVariants = [
  {
    id: 'red_1000', name: 'Aavin TeaMate 1000ml', targetPkts: 12,
    color: 'border-rose-200 bg-white', tagColor: 'border-rose-200 bg-rose-50 text-rose-800',
    barTrack: 'bg-red-100', barFill: 'bg-red-600',
  },
  {
    id: 'red_500', name: 'Aavin TeaMate 500ml', targetPkts: 24,
    color: 'border-orange-200 bg-white', tagColor: 'border-orange-200 bg-orange-50 text-orange-800',
    barTrack: 'bg-red-100', barFill: 'bg-red-500',
  },
  {
    id: 'blue_500', name: 'Aavin Delite 500ml', targetPkts: 24,
    color: 'border-blue-200 bg-white', tagColor: 'border-blue-200 bg-blue-50 text-blue-800',
    barTrack: 'bg-blue-100', barFill: 'bg-blue-700',
  },
  {
    id: 'blue_200', name: 'Aavin Delite 200ml', targetPkts: 60,
    color: 'border-sky-200 bg-white', tagColor: 'border-sky-200 bg-sky-50 text-sky-800',
    barTrack: 'bg-blue-100', barFill: 'bg-blue-500',
  },
  {
    id: 'gold_500', name: 'Aavin Gold 500ml', targetPkts: 24,
    color: 'border-amber-200 bg-white', tagColor: 'border-amber-200 bg-amber-50 text-amber-800',
    barTrack: 'bg-amber-100', barFill: 'bg-amber-500',
  },
];

export function milkVariantName(id: string) {
  return milkVariants.find((variant) => variant.id === id)?.name ?? id.replaceAll('_', ' ');
}

export function milkVariantBarColors(id: string) {
  const variant = milkVariants.find((v) => v.id === id);
  return {
    track: variant?.barTrack ?? 'bg-blue-100',
    fill: variant?.barFill ?? 'bg-blue-700',
  };
}
