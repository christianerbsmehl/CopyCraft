/** Minutes and seconds; 75 sectors are a second. */
export const clock = (sectors: number) => {
  const seconds = Math.max(0, Math.floor(sectors / 75));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
};
