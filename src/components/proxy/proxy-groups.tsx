import { useEffect, useRef, useState } from "react";
import { useLockFn } from "ahooks";
import { listen } from "@tauri-apps/api/event";
import { Virtuoso, type VirtuosoHandle } from "react-virtuoso";
import {
  getConnections,
  providerHealthCheck,
  updateProxy,
  deleteConnection,
  getGroupProxyDelays,
} from "@/services/api";
import {
  checkGroupChinaStatus,
  checkGroupIpVersions,
} from "@/services/cmds";
import { useProfiles } from "@/hooks/use-profiles";
import { useVerge } from "@/hooks/use-verge";
import { BaseEmpty, Notice } from "../base";
import { useRenderList } from "./use-render-list";
import { ProxyRender } from "./proxy-render";
import delayManager from "@/services/delay";
import { useTranslation } from "react-i18next";

const CHINA_CHECK_PROGRESS_EVENT = "verge://china-check-progress";
const IP_VERSION_PROGRESS_EVENT = "verge://ip-version-progress";

interface LiveNodeIpInfo {
  version: "ipv4" | "ipv6";
  ip: string;
  startTs: number;
  v4Count: number;
  v6Count: number;
}

interface Props {
  mode: string;
}

export const ProxyGroups = (props: Props) => {
  const { t } = useTranslation();
  const { mode } = props;

  const { renderList, onProxies, onHeadState } = useRenderList(mode);

  const { verge } = useVerge();
  const { current, patchCurrent } = useProfiles();
  const timeout = verge?.default_latency_timeout || 10000;

  const virtuosoRef = useRef<VirtuosoHandle>(null);
  const [chinaMap, setChinaMap] = useState<Record<string, INodeChinaStatus>>({});
  const [probedIpMap, setProbedIpMap] = useState<Record<string, INodeIpVersion>>(
    {}
  );
  const [liveIpMap, setLiveIpMap] = useState<Record<string, LiveNodeIpInfo>>({});
  const [checkingChinaGroups, setCheckingChinaGroups] = useState<
    Record<string, boolean>
  >({});

  useEffect(() => {
    let unlistenChina: (() => void) | undefined;
    let unlistenIp: (() => void) | undefined;

    void listen<INodeChinaStatus>(CHINA_CHECK_PROGRESS_EVENT, (event) => {
      const item = event.payload;
      if (!item?.group || !item?.name) return;
      const key = `${item.group}::${item.name}`;
      setChinaMap((prev) => ({ ...prev, [key]: item }));
    }).then((fn) => {
      unlistenChina = fn;
    });

    void listen<INodeIpVersion>(IP_VERSION_PROGRESS_EVENT, (event) => {
      const item = event.payload;
      if (!item?.group || !item?.name) return;
      const key = `${item.group}::${item.name}`;
      setProbedIpMap((prev) => ({ ...prev, [key]: item }));
    }).then((fn) => {
      unlistenIp = fn;
    });

    return () => {
      if (unlistenChina) unlistenChina();
      if (unlistenIp) unlistenIp();
    };
  }, []);

  // 实时监测正在使用中的节点实际走的是 IPv4 还是 IPv6
  useEffect(() => {
    let cancelled = false;

    const pollConnections = async () => {
      try {
        const res = await getConnections();
        if (cancelled) return;
        const next: Record<string, LiveNodeIpInfo> = {};
        const conns = res?.connections ?? [];
        for (const conn of conns) {
          const remote = conn.metadata?.remoteDestination?.trim();
          const nodeName = conn.chains?.[0];
          if (!remote || !nodeName) continue;
          const version: "ipv4" | "ipv6" = remote.includes(":")
            ? "ipv6"
            : "ipv4";
          const startTs = Date.parse(conn.start || "") || 0;
          const existing = next[nodeName];
          if (!existing) {
            next[nodeName] = {
              version,
              ip: remote,
              startTs,
              v4Count: version === "ipv4" ? 1 : 0,
              v6Count: version === "ipv6" ? 1 : 0,
            };
          } else {
            if (version === "ipv4") existing.v4Count += 1;
            else existing.v6Count += 1;
            if (startTs >= existing.startTs) {
              existing.version = version;
              existing.ip = remote;
              existing.startTs = startTs;
            }
          }
        }
        setLiveIpMap(next);
      } catch {
        // ignore transient polling errors
      }
    };

    void pollConnections();
    const timer = window.setInterval(() => {
      void pollConnections();
    }, 2000);

    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  // 切换分组的节点代理
  const handleChangeProxy = useLockFn(
    async (group: IProxyGroupItem, proxy: IProxyItem) => {
      if (!["Selector", "URLTest", "Fallback"].includes(group.type)) return;

      const { name, now } = group;
      await updateProxy(name, proxy.name);
      onProxies();

      // 断开连接
      if (verge?.auto_close_connection) {
        getConnections().then(({ connections }) => {
          connections.forEach((conn) => {
            if (conn.chains.includes(now!)) {
              deleteConnection(conn.id);
            }
          });
        });
      }

      // 保存到selected中
      if (!current) return;
      if (!current.selected) current.selected = [];

      const index = current.selected.findIndex(
        (item) => item.name === group.name
      );

      if (index < 0) {
        current.selected.push({ name, now: proxy.name });
      } else {
        current.selected[index] = { name, now: proxy.name };
      }
      await patchCurrent({ selected: current.selected });
    }
  );

  // 测全部延迟
  const handleCheckAll = useLockFn(async (groupName: string) => {
    const proxies = renderList
      .filter(
        (e) => e.group?.name === groupName && (e.type === 2 || e.type === 4)
      )
      .flatMap((e) => e.proxyCol || e.proxy!)
      .filter(Boolean);

    const providers = new Set(proxies.map((p) => p!.provider!).filter(Boolean));

    if (providers.size) {
      Promise.allSettled(
        [...providers].map((p) => providerHealthCheck(p))
      ).then(() => onProxies());
    }

    const names = proxies.filter((p) => !p!.provider).map((p) => p!.name);
    const allNames = [...new Set(proxies.map((p) => p!.name))];

    // 同步探测各节点实际连向 IPv4 还是 IPv6（不阻塞延迟测试）
    if (allNames.length > 0) {
      void checkGroupIpVersions(groupName, allNames).catch(() => {});
    }

    await Promise.race([
      delayManager.checkListDelay(names, groupName, timeout),
      getGroupProxyDelays(groupName, delayManager.getUrl(groupName), timeout), // 查询group delays 将清除fixed(不关注调用结果)
    ]);

    onProxies();
  });

  // 批量检测代理组下所有线路是否送中
  const handleCheckChina = useLockFn(async (groupName: string) => {
    if (checkingChinaGroups[groupName]) return;

    const proxies = renderList
      .filter(
        (e) => e.group?.name === groupName && (e.type === 2 || e.type === 4)
      )
      .flatMap((e) => e.proxyCol || e.proxy!)
      .filter(Boolean);

    const names = [...new Set(proxies.map((p) => p!.name))];
    if (names.length === 0) {
      Notice.error("当前代理组没有可检测的节点");
      return;
    }

    setCheckingChinaGroups((prev) => ({ ...prev, [groupName]: true }));
    setChinaMap((prev) => {
      const next = { ...prev };
      names.forEach((n) => {
        delete next[`${groupName}::${n}`];
      });
      return next;
    });

    try {
      const results = await checkGroupChinaStatus(groupName, names);
      const chinaCount = results.filter((r) => r.is_china).length;
      if (chinaCount > 0) {
        Notice.error(
          `「${groupName}」检测完成：发现 ${chinaCount} 个送中节点`
        );
      } else {
        Notice.success(`「${groupName}」检测完成：未发现送中节点`);
      }
    } catch (err: any) {
      Notice.error(err?.message || String(err));
    } finally {
      setCheckingChinaGroups((prev) => ({ ...prev, [groupName]: false }));
    }
  });

  // 滚到对应的节点
  const handleLocation = (group: IProxyGroupItem) => {
    if (!group) return;
    const { name, now } = group;

    const index = renderList.findIndex(
      (e) =>
        e.group?.name === name &&
        ((e.type === 2 && e.proxy?.name === now) ||
          (e.type === 4 && e.proxyCol?.some((p) => p.name === now)))
    );

    if (index >= 0) {
      virtuosoRef.current?.scrollToIndex?.({
        index,
        align: "center",
        behavior: "smooth",
      });
    }
  };

  if (mode === "direct") {
    return <BaseEmpty text={t("clash_mode_direct")} />;
  }

  const buildIpDisplayMap = (groupName?: string) => {
    const map: Record<string, IIpDisplayInfo> = {};
    if (!groupName) return map;
    const prefix = `${groupName}::`;
    Object.keys(probedIpMap).forEach((k) => {
      if (!k.startsWith(prefix)) return;
      const item = probedIpMap[k];
      if (item.version === "ipv4" || item.version === "ipv6") {
        map[item.name] = {
          version: item.version,
          isLive: false,
          title: `测速探测 · ${item.version.toUpperCase()}${item.ip ? ` (${item.ip})` : ""}`,
        };
      }
    });
    Object.keys(liveIpMap).forEach((nodeName) => {
      const live = liveIpMap[nodeName];
      const both = live.v4Count > 0 && live.v6Count > 0;
      const detail = both
        ? `当前活跃: IPv6×${live.v6Count}, IPv4×${live.v4Count}`
        : `当前活跃: ${live.version.toUpperCase()}×${live.version === "ipv6" ? live.v6Count : live.v4Count}`;
      map[nodeName] = {
        version: live.version,
        isLive: true,
        title: `实时连接 · ${live.version.toUpperCase()} (${live.ip}) | ${detail}`,
      };
    });
    return map;
  };

  return (
    <Virtuoso
      ref={virtuosoRef}
      style={{ height: "calc(100% - 16px)" }}
      totalCount={renderList.length}
      increaseViewportBy={256}
      itemContent={(index) => (
        <ProxyRender
          key={renderList[index].key}
          item={renderList[index]}
          indent={mode === "rule" || mode === "script"}
          chinaMap={chinaMap}
          ipDisplayMap={buildIpDisplayMap(renderList[index].group?.name)}
          checkingChina={
            !!checkingChinaGroups[renderList[index].group?.name || ""]
          }
          onLocation={handleLocation}
          onCheckAll={handleCheckAll}
          onCheckChina={handleCheckChina}
          onHeadState={onHeadState}
          onChangeProxy={handleChangeProxy}
        />
      )}
    />
  );
};
