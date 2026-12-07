import { CircleCheck, CircleDashed, CircleQuestionMark, CircleX, Moon, TriangleAlert, type LucideIcon } from 'lucide-react';
import type { TargetStatus } from '../../api/types';
import { t } from '../../i18n';

export interface StatusMeta {
  label: string;
  /** 一句话解释，用在提示和图例里。 */
  hint: string;
  Icon: LucideIcon;
  /** 类名写全，Tailwind 才能扫描到。 */
  text: string;
  bg: string;
  stroke: string;
  border: string;
}

/** 状态的文案、图标和颜色。颜色从不单独承担含义：每处都同时带图标或文字。 */
export function statusMeta(): Record<TargetStatus, StatusMeta> {
  return {
    up: {
      label: t('Healthy', '正常'),
      hint: t('Every backend on this node is ready', '本节点的后端全部就绪'),
      Icon: CircleCheck, text: 'text-ok', bg: 'bg-ok', stroke: 'stroke-ok', border: 'border-l-ok',
    },
    degraded: {
      label: t('Degraded', '部分就绪'),
      hint: t('Some backends on this node are not ready; still reported as up', '本节点有后端未就绪，仍上报正常'),
      Icon: TriangleAlert, text: 'text-warn', bg: 'bg-warn', stroke: 'stroke-warn', border: 'border-l-warn',
    },
    down: {
      label: t('Unhealthy', '异常'),
      hint: t('Reported as down once it lasts longer than down_after', '持续超过 down_after 后上报 Down'),
      Icon: CircleX, text: 'text-bad', bg: 'bg-bad', stroke: 'stroke-bad', border: 'border-l-bad',
    },
    idle: {
      label: t('Idle', '空闲'),
      hint: t('Scaled to zero by KEDA; reported as up', '被 KEDA 缩到 0，按正常上报'),
      Icon: Moon, text: 'text-info', bg: 'bg-info', stroke: 'stroke-info', border: 'border-l-info',
    },
    elsewhere: {
      label: t('Other nodes', '不在本节点'),
      hint: t('All backends run on other nodes; this node does not report it', '后端都在别的节点上，本节点不上报'),
      Icon: CircleDashed, text: 'text-dim', bg: 'bg-dim', stroke: 'stroke-dim', border: 'border-l-dim',
    },
    unknown: {
      label: t('Unknown', '未知'),
      hint: t('The cluster has not finished syncing', '集群还没有同步完成'),
      Icon: CircleQuestionMark, text: 'text-dim', bg: 'bg-line-2', stroke: 'stroke-line-2', border: 'border-l-line-2',
    },
  };
}

/** 展示顺序：最需要处理的在前。 */
export const STATUS_ORDER: TargetStatus[] = ['down', 'degraded', 'up', 'idle', 'elsewhere', 'unknown'];

/** "命名空间/名称" 拆开；格式不对时整串当名称。 */
export function splitService(service: string): { namespace: string; name: string } {
  const i = service.indexOf('/');
  return i < 0 ? { namespace: '', name: service } : { namespace: service.slice(0, i), name: service.slice(i + 1) };
}
