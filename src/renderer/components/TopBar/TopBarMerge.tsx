import type { JSX } from 'react'
import { MergedGlass } from '@/components/ui/MergedGlass'
import { TOP_BAR_MERGE } from './top-bar-merge'
import './top-bar-merge.css'

/**
 * The Home | Server bar's merged glass (top-bar-merge.ts). First in the
 * bar's left cluster (DesktopChromeLeft draws it, with the bar's switch on),
 * so every piece after it paints over it. Every bar with the cluster has
 * one: the Agents and Home bar, the pages' bars and the connecting bar.
 */
export default function TopBarMerge(): JSX.Element {
  return <MergedGlass spec={TOP_BAR_MERGE} className="top-bar-merge" testId="top-bar-merge" />
}
