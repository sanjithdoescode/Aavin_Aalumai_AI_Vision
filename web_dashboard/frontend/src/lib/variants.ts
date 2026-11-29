export const milkVariants = [
  {
    id: 'red_1000', name: 'Red Full Cream 1 L', targetPkts: 12,
    color: 'border-rose-200 bg-white', tagColor: 'border-rose-200 bg-rose-50 text-rose-800',
  },
  {
    id: 'red_500', name: 'Red Full Cream 500 ml', targetPkts: 24,
    color: 'border-orange-200 bg-white', tagColor: 'border-orange-200 bg-orange-50 text-orange-800',
  },
  {
    id: 'blue_500', name: 'Blue Toned 500 ml', targetPkts: 24,
    color: 'border-blue-200 bg-white', tagColor: 'border-blue-200 bg-blue-50 text-blue-800',
  },
  {
    id: 'blue_200', name: 'Blue Toned 200 ml', targetPkts: 60,
    color: 'border-sky-200 bg-white', tagColor: 'border-sky-200 bg-sky-50 text-sky-800',
  },
  {
    id: 'gold_500', name: 'Gold Rich Special 500 ml', targetPkts: 24,
    color: 'border-amber-200 bg-white', tagColor: 'border-amber-200 bg-amber-50 text-amber-800',
  },
];

export function milkVariantName(id: string) {
  return milkVariants.find((variant) => variant.id === id)?.name ?? id.replaceAll('_', ' ');
}
