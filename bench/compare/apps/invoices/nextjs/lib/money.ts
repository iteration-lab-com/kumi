const format = new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });

/** Integer cents as `1,234.50`. */
export const money = (cents: number) => format.format(cents / 100);
