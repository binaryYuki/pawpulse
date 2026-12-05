import { cn } from '../../lib/cn';

/** 带边框、可横向滚动的表格容器。窄屏时表格保持最小宽度，整体横向滚动。 */
export function Table({ className, minWidth = 620, ...props }: React.ComponentProps<'table'> & { minWidth?: number }) {
  return (
    <div className="overflow-x-auto rounded-xl border border-line bg-surface shadow-card">
      <table className={cn('w-full border-collapse text-left', className)} style={{ minWidth }} {...props} />
    </div>
  );
}

export function Th({ className, ...props }: React.ComponentProps<'th'>) {
  return (
    <th
      scope="col"
      className={cn('border-b border-line bg-surface-2/50 px-3.5 py-2.5 text-xs font-semibold whitespace-nowrap text-dim', className)}
      {...props}
    />
  );
}

export function Tr({ className, ...props }: React.ComponentProps<'tr'>) {
  return <tr className={cn('transition-colors hover:bg-surface-2/40 [&:last-child>*]:border-b-0', className)} {...props} />;
}

export function Td({ className, ...props }: React.ComponentProps<'td'>) {
  return <td className={cn('border-b border-line px-3.5 py-2.5 align-top', className)} {...props} />;
}

/** 行标题单元格（每行的第一列）。 */
export function RowTh({ className, ...props }: React.ComponentProps<'th'>) {
  return <th scope="row" className={cn('border-b border-line px-3.5 py-2.5 align-top font-medium', className)} {...props} />;
}
