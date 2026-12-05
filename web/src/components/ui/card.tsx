import { cn } from '../../lib/cn';

export function Card({ className, ...props }: React.ComponentProps<'section'>) {
  return (
    <section
      className={cn('flex min-w-0 flex-col gap-3 rounded-xl border border-line bg-surface p-4 shadow-card sm:p-5', className)}
      {...props}
    />
  );
}

/** 卡片标题行：左边图标 + 标题，右边可放操作。 */
export function CardHeader({
  icon,
  title,
  id,
  children,
  className,
}: {
  icon?: React.ReactNode;
  title: React.ReactNode;
  id?: string;
  children?: React.ReactNode;
  className?: string;
}) {
  return (
    <div className={cn('flex min-h-7 flex-wrap items-center justify-between gap-2', className)}>
      <h2 id={id} className="flex items-center gap-2 text-[13px] font-semibold tracking-wide text-fg-2 [&_svg]:size-4 [&_svg]:text-dim">
        {icon}
        {title}
      </h2>
      {children}
    </div>
  );
}
