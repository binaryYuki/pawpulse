import { Slot } from 'radix-ui';
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '../../lib/cn';

const buttonVariants = cva(
  'inline-flex shrink-0 items-center justify-center gap-1.5 rounded-lg border font-medium whitespace-nowrap no-underline transition-colors hover:no-underline disabled:cursor-not-allowed disabled:opacity-50 [&_svg]:size-4 [&_svg]:shrink-0',
  {
    variants: {
      variant: {
        default: 'border-line-2 bg-surface-2 text-fg hover:border-dim',
        primary: 'brand-gradient border-transparent font-semibold text-on-brand hover:brightness-110',
        ghost: 'border-transparent bg-transparent text-fg-2 hover:bg-surface-2 hover:text-fg',
        danger: 'border-bad/50 bg-bad/15 font-semibold text-bad hover:bg-bad/25',
        'danger-ghost': 'border-transparent bg-transparent text-bad hover:bg-bad/12',
      },
      size: {
        default: 'h-9 px-3.5',
        sm: 'h-7 rounded-md px-2.5 text-[12.5px] [&_svg]:size-3.5',
        icon: 'size-9',
      },
    },
    defaultVariants: { variant: 'default', size: 'default' },
  },
);

type ButtonProps = React.ComponentProps<'button'> &
  VariantProps<typeof buttonVariants> & {
    /** 把样式套到唯一的子元素上（例如路由的 Link）。 */
    asChild?: boolean;
  };

export function Button({ className, variant, size, asChild, type, ...props }: ButtonProps) {
  const Comp = asChild ? Slot.Root : 'button';
  return (
    <Comp
      className={cn(buttonVariants({ variant, size }), className)}
      {...(asChild ? {} : { type: type ?? 'button' })}
      {...props}
    />
  );
}
