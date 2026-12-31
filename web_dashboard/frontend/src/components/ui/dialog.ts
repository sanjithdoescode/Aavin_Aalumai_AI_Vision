/** Keep the native modal lifecycle in sync with React mounts and unmounts. */
export function showDialog(dialog: HTMLDialogElement | null) {
  if (!dialog) return;
  if (dialog.showModal) dialog.showModal();
  else dialog.open = true;
  return () => dialog.close?.();
}
