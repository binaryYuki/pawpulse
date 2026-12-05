import { Tooltip as TooltipPrimitive } from 'radix-ui';

/** 悬停或聚焦时显示的说明。触发元素必须能获得键盘焦点。 */
export function Tooltip({ content, children }: { content: string; children: React.ReactElement }) {
  return (
    <TooltipPrimitive.Provider delayDuration={200}>
      <TooltipPrimitive.Root>
        <TooltipPrimitive.Trigger asChild>{children}</TooltipPrimitive.Trigger>
        <TooltipPrimitive.Portal>
          <TooltipPrimitive.Content
            sideOffset={6}
            className="z-50 max-w-64 animate-fade-in rounded-lg border border-line-2 bg-surface-2 px-2.5 py-1.5 text-[12.5px] leading-snug text-fg shadow-pop"
          >
            {content}
          </TooltipPrimitive.Content>
        </TooltipPrimitive.Portal>
      </TooltipPrimitive.Root>
    </TooltipPrimitive.Provider>
  );
}
