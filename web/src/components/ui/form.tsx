import { Checkbox as CheckboxPrimitive, Select as SelectPrimitive, ToggleGroup } from 'radix-ui';
import { Check, ChevronDown } from 'lucide-react';
import { cn } from '../../lib/cn';

export function Input({ className, ...props }: React.ComponentProps<'input'>) {
  return (
    <input
      className={cn(
        'h-9 w-full min-w-0 rounded-lg border border-line-2 bg-bg px-3 text-fg transition-colors placeholder:text-dim hover:border-dim disabled:cursor-not-allowed disabled:opacity-50',
        className,
      )}
      {...props}
    />
  );
}

export function Checkbox({ className, ...props }: React.ComponentProps<typeof CheckboxPrimitive.Root>) {
  return (
    <CheckboxPrimitive.Root
      className={cn(
        'inline-flex size-[18px] shrink-0 items-center justify-center rounded-[5px] border border-line-2 bg-bg align-middle transition-colors hover:border-dim disabled:cursor-not-allowed disabled:opacity-40 data-[state=checked]:border-transparent data-[state=checked]:bg-pink data-[state=checked]:text-on-brand',
        className,
      )}
      {...props}
    >
      <CheckboxPrimitive.Indicator>
        <Check className="size-3.5" strokeWidth={3} aria-hidden="true" />
      </CheckboxPrimitive.Indicator>
    </CheckboxPrimitive.Root>
  );
}

interface SelectProps<T extends string> {
  value: T;
  onValueChange: (v: T) => void;
  options: ReadonlyArray<{ value: T; label: string }>;
  disabled?: boolean;
  'aria-label': string;
  className?: string;
}

/** 小号下拉框，用在表格单元格里。 */
export function Select<T extends string>({ value, onValueChange, options, disabled, className, ...rest }: SelectProps<T>) {
  return (
    <SelectPrimitive.Root value={value} onValueChange={(v) => onValueChange(v as T)} disabled={disabled}>
      <SelectPrimitive.Trigger
        aria-label={rest['aria-label']}
        className={cn(
          'inline-flex h-7 items-center justify-between gap-1.5 rounded-md border border-line-2 bg-bg pr-1.5 pl-2.5 text-[12.5px] whitespace-nowrap transition-colors hover:border-dim disabled:cursor-progress disabled:opacity-60',
          className,
        )}
      >
        <SelectPrimitive.Value />
        <SelectPrimitive.Icon>
          <ChevronDown className="size-3.5 text-dim" aria-hidden="true" />
        </SelectPrimitive.Icon>
      </SelectPrimitive.Trigger>
      <SelectPrimitive.Portal>
        <SelectPrimitive.Content
          position="popper"
          sideOffset={4}
          className="z-50 min-w-(--radix-select-trigger-width) animate-pop-in overflow-hidden rounded-lg border border-line-2 bg-surface p-1 shadow-pop"
        >
          <SelectPrimitive.Viewport>
            {options.map((o) => (
              <SelectPrimitive.Item
                key={o.value}
                value={o.value}
                className="flex cursor-pointer items-center justify-between gap-3 rounded-md px-2.5 py-1.5 text-[13px] outline-none select-none data-[highlighted]:bg-surface-2"
              >
                <SelectPrimitive.ItemText>{o.label}</SelectPrimitive.ItemText>
                <SelectPrimitive.ItemIndicator>
                  <Check className="size-3.5 text-pink" aria-hidden="true" />
                </SelectPrimitive.ItemIndicator>
              </SelectPrimitive.Item>
            ))}
          </SelectPrimitive.Viewport>
        </SelectPrimitive.Content>
      </SelectPrimitive.Portal>
    </SelectPrimitive.Root>
  );
}

interface SegmentedProps<T extends string> {
  value: T;
  onValueChange: (v: T) => void;
  options: ReadonlyArray<{ value: T; label: React.ReactNode; lang?: string }>;
  'aria-label': string;
  size?: 'default' | 'sm';
  className?: string;
}

/** 分段选择：一组里只能选一个，方向键可在选项间移动。 */
export function Segmented<T extends string>({ value, onValueChange, options, size = 'default', className, ...rest }: SegmentedProps<T>) {
  return (
    <ToggleGroup.Root
      type="single"
      value={value}
      // 点已选中的那一项时 Radix 会给空串，这里不允许取消选中。
      onValueChange={(v) => { if (v) onValueChange(v as T); }}
      aria-label={rest['aria-label']}
      className={cn('inline-flex rounded-lg border border-line bg-bg p-0.5', className)}
    >
      {options.map((o) => (
        <ToggleGroup.Item
          key={o.value}
          value={o.value}
          lang={o.lang}
          className={cn(
            'rounded-md text-fg-2 transition-colors hover:text-fg data-[state=on]:bg-surface-2 data-[state=on]:font-semibold data-[state=on]:text-fg data-[state=on]:shadow-card',
            size === 'sm' ? 'px-2.5 py-0.5 text-[12.5px]' : 'px-3 py-1 text-[13px]',
          )}
        >
          {o.label}
        </ToggleGroup.Item>
      ))}
    </ToggleGroup.Root>
  );
}
