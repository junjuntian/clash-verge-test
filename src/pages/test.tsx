import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLockFn } from "ahooks";
import { listen } from "@tauri-apps/api/event";
import {
  AccessTimeOutlined,
  CancelOutlined,
  CheckCircleOutlined,
  HelpOutlined,
  PendingOutlined,
  RefreshRounded,
  TravelExploreRounded,
  WarningAmberRounded,
} from "@mui/icons-material";
import {
  Alert,
  Box,
  Button,
  Card,
  Chip,
  CircularProgress,
  Divider,
  Grid,
  Tooltip,
  Typography,
  alpha,
  useTheme,
} from "@mui/material";
import { BaseEmpty, BasePage, Notice } from "@/components/base";
import {
  checkIpChinaStatus,
  checkMediaUnlock,
  checkMediaUnlockItem,
  getUnlockItems,
} from "@/services/cmds";

const UNLOCK_RESULTS_STORAGE_KEY = "clash_verge_unlock_results";
const GEMINI_CHINA_STORAGE_KEY = "clash_verge_gemini_china_result";
const UNLOCK_PROGRESS_EVENT = "verge://unlock-check-progress";

const STATUS_LABEL_KEYS: Record<string, string> = {
  Pending: "unlock.status.pending",
  Yes: "unlock.status.yes",
  No: "unlock.status.no",
  Failed: "unlock.status.failed",
  Risky: "unlock.status.risky",
  Soon: "unlock.status.soon",
  Completed: "unlock.status.completed",
  Unknown: "unlock.status.unknown",
  "Disallowed ISP": "unlock.status.disallowedIsp",
  "Originals Only": "unlock.status.originalsOnly",
  "No (IP Banned By Disney+)": "unlock.status.noDisney",
  "Unsupported Country/Region": "unlock.status.unsupportedRegion",
  "Failed (Network Connection)": "unlock.status.failedNetwork",
};

const VERDICT_META: Record<
  IIpChinaCheckResult["verdict"],
  {
    color: "success" | "warning" | "error" | "info";
    severity: "success" | "warning" | "error" | "info";
    labelKey: string;
  }
> = {
  clean: { color: "success", severity: "success", labelKey: "verdict.clean" },
  suspected: {
    color: "warning",
    severity: "warning",
    labelKey: "verdict.suspected",
  },
  hk_mo: { color: "warning", severity: "warning", labelKey: "verdict.hk_mo" },
  china: { color: "error", severity: "error", labelKey: "verdict.china" },
  unsupported: {
    color: "error",
    severity: "error",
    labelKey: "verdict.unsupported",
  },
  failed: { color: "info", severity: "info", labelKey: "verdict.failed" },
};

const normalizeUnlockName = (name: string) => name.trim().toLowerCase();

const getStatusPriority = (status: string) => (status === "Pending" ? 0 : 1);

const mergeOptionalFields = (preferred: IUnlockItem, fallback: IUnlockItem) => ({
  ...preferred,
  region: preferred.region ?? fallback.region,
  check_time: preferred.check_time ?? fallback.check_time,
});

const dedupeUnlockItems = (items: IUnlockItem[]) => {
  const map = new Map<string, IUnlockItem>();
  items.forEach((item) => {
    const key = normalizeUnlockName(item.name);
    const existing = map.get(key);
    if (!existing) {
      map.set(key, item);
      return;
    }
    const existingPriority = getStatusPriority(existing.status);
    const itemPriority = getStatusPriority(item.status);
    if (itemPriority > existingPriority) {
      map.set(key, mergeOptionalFields(item, existing));
    } else if (itemPriority < existingPriority) {
      map.set(key, mergeOptionalFields(existing, item));
    } else {
      map.set(key, mergeOptionalFields(item, existing));
    }
  });
  return Array.from(map.values());
};

const TestPage = () => {
  const { t } = useTranslation();
  const theme = useTheme();
  const isDark = theme.palette.mode === "dark";

  const [unlockItems, setUnlockItems] = useState<IUnlockItem[]>([]);
  const unlockItemsRef = useRef<IUnlockItem[]>([]);
  const [isCheckingAll, setIsCheckingAll] = useState(false);
  const [isCheckingGemini, setIsCheckingGemini] = useState(false);
  const [loadingItems, setLoadingItems] = useState<string[]>([]);
  const [geminiResult, setGeminiResult] = useState<IIpChinaCheckResult | null>(
    () => {
      try {
        const raw = localStorage.getItem(GEMINI_CHINA_STORAGE_KEY);
        return raw ? (JSON.parse(raw) as IIpChinaCheckResult) : null;
      } catch {
        return null;
      }
    }
  );

  const saveResultsToStorage = (items: IUnlockItem[]) => {
    try {
      localStorage.setItem(UNLOCK_RESULTS_STORAGE_KEY, JSON.stringify(items));
    } catch (err) {
      console.error("Failed to save results to storage:", err);
    }
  };

  useEffect(() => {
    let storedItems: IUnlockItem[] = [];
    try {
      const itemsJson = localStorage.getItem(UNLOCK_RESULTS_STORAGE_KEY);
      if (itemsJson) {
        storedItems = dedupeUnlockItems(JSON.parse(itemsJson) as IUnlockItem[]);
      }
    } catch (err) {
      console.error("Failed to load results from storage:", err);
    }

    void (async () => {
      try {
        const defaultItems = await getUnlockItems();
        const existingMap = new Map(
          storedItems.map((item) => [normalizeUnlockName(item.name), item])
        );
        const mergedItems = defaultItems.map((item) => {
          const matchedItem = existingMap.get(normalizeUnlockName(item.name));
          return matchedItem ? { ...matchedItem, name: item.name } : item;
        });

        const sortedItems = mergedItems.sort((a, b) =>
          a.name.localeCompare(b.name)
        );
        unlockItemsRef.current = sortedItems;
        setUnlockItems(sortedItems);
      } catch (err: any) {
        console.error("Failed to get unlock items:", err);
      }
    })();
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<IUnlockItem>(UNLOCK_PROGRESS_EVENT, (event) => {
      const result = event.payload;
      if (!result?.name) return;
      const updatedItems = unlockItemsRef.current.map((item) =>
        item.name === result.name ? result : item
      );
      unlockItemsRef.current = updatedItems;
      setUnlockItems(updatedItems);
      setLoadingItems((items) => items.filter((name) => name !== result.name));
    }).then((fn) => {
      unlisten = fn;
    });

    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const checkAllMedia = useLockFn(async () => {
    try {
      setIsCheckingAll(true);
      setLoadingItems(unlockItemsRef.current.map((item) => item.name));
      const result = await checkMediaUnlock();
      const sortedItems = result.sort((a, b) => a.name.localeCompare(b.name));
      unlockItemsRef.current = sortedItems;
      setUnlockItems(sortedItems);
      saveResultsToStorage(sortedItems);
    } catch (err: any) {
      Notice.error(err?.message || t("unlock.messages.detectionTimeout"));
      console.error("Failed to check media unlock:", err);
    } finally {
      setLoadingItems([]);
      setIsCheckingAll(false);
    }
  });

  const checkGeminiOnly = useLockFn(async () => {
    setIsCheckingGemini(true);
    setLoadingItems((items) =>
      items.includes("Gemini") ? items : [...items, "Gemini"]
    );
    try {
      const res = await checkIpChinaStatus();
      setGeminiResult(res);
      try {
        localStorage.setItem(GEMINI_CHINA_STORAGE_KEY, JSON.stringify(res));
      } catch {
        // ignore storage errors
      }
      if (res.gemini_item) {
        const updatedItems = unlockItemsRef.current.map((item) =>
          item.name === "Gemini" ? res.gemini_item : item
        );
        unlockItemsRef.current = updatedItems;
        setUnlockItems(updatedItems);
        saveResultsToStorage(updatedItems);
      }
    } catch (err: any) {
      Notice.error(err?.message || String(err));
    } finally {
      setLoadingItems((items) => items.filter((name) => name !== "Gemini"));
      setIsCheckingGemini(false);
    }
  });

  const checkSingleMedia = async (name: string) => {
    if (name === "Gemini") {
      await checkGeminiOnly();
      return;
    }
    setLoadingItems((items) => (items.includes(name) ? items : [...items, name]));
    try {
      const result = await checkMediaUnlockItem(name);
      const updatedItems = unlockItemsRef.current.map((item) =>
        item.name === name ? result : item
      );
      unlockItemsRef.current = updatedItems;
      setUnlockItems(updatedItems);
      saveResultsToStorage(updatedItems);
    } catch (err: any) {
      Notice.error(err?.message || `${name} ${t("unlock.status.failed")}`);
      console.error(`Failed to check ${name}:`, err);
    } finally {
      setLoadingItems((items) => items.filter((item) => item !== name));
    }
  };

  const getGeminiFriendlyLabel = (item: IUnlockItem) => {
    if (item.name !== "Gemini" || item.status === "Pending") return null;
    const region = (item.region || "").toUpperCase();
    if (region.includes("CHN")) return t("verdict.china");
    if (region.includes("HKG") || region.includes("MAC")) {
      return t("verdict.hk_mo");
    }
    if (item.status === "Yes") return t("verdict.clean");
    if (item.status === "No") return t("verdict.unsupported");
    return null;
  };

  const getStatusColor = (status: string) => {
    if (status === "Pending") return "default" as const;
    if (status === "Yes") return "success" as const;
    if (status === "No") return "error" as const;
    if (status === "Soon" || status === "Risky") return "warning" as const;
    if (status.includes("Failed")) return "error" as const;
    if (status === "Completed") return "info" as const;
    if (
      status === "Disallowed ISP" ||
      status === "Blocked" ||
      status === "Unsupported Country/Region"
    ) {
      return "error" as const;
    }
    return "default" as const;
  };

  const getStatusIcon = (status: string) => {
    if (status === "Pending") return <PendingOutlined />;
    if (status === "Yes") return <CheckCircleOutlined />;
    if (status === "No") return <CancelOutlined />;
    if (status === "Soon" || status === "Risky") return <WarningAmberRounded />;
    if (status === "Completed") return <AccessTimeOutlined />;
    return <HelpOutlined />;
  };

  const getStatusBorderColor = (status: string) => {
    if (status === "Yes") return theme.palette.success.main;
    if (status === "No") return theme.palette.error.main;
    if (status === "Soon" || status === "Risky")
      return theme.palette.warning.main;
    if (status.includes("Failed")) return theme.palette.error.main;
    if (status === "Completed") return theme.palette.info.main;
    return theme.palette.divider;
  };

  const geminiMeta = geminiResult
    ? VERDICT_META[geminiResult.verdict] ?? VERDICT_META.failed
    : null;

  return (
    <BasePage
      title={t("unlock.title")}
      header={
        <Box sx={{ display: "flex", alignItems: "center", gap: 1 }}>
          <Button
            variant="outlined"
            size="small"
            disabled={isCheckingGemini || isCheckingAll}
            onClick={checkGeminiOnly}
            startIcon={
              isCheckingGemini ? (
                <CircularProgress size={16} color="inherit" />
              ) : (
                <TravelExploreRounded />
              )
            }
          >
            {isCheckingGemini ? t("unlock.testingGemini") : t("unlock.testGemini")}
          </Button>
          <Button
            variant="contained"
            size="small"
            disabled={
              unlockItems.length === 0 ||
              isCheckingAll ||
              loadingItems.length > 0
            }
            onClick={checkAllMedia}
            startIcon={
              isCheckingAll ? (
                <CircularProgress size={16} color="inherit" />
              ) : (
                <RefreshRounded />
              )
            }
          >
            {isCheckingAll ? t("unlock.testing") : t("Test All")}
          </Button>
        </Box>
      }
    >
      {geminiResult && geminiMeta && (
        <Alert
          severity={geminiMeta.severity}
          sx={{ mb: 1.5, borderRadius: 2 }}
          action={
            <Chip
              size="small"
              color={geminiMeta.color}
              label={t(geminiMeta.labelKey)}
              sx={{ fontWeight: 700 }}
            />
          }
        >
          <Box>
            <Typography variant="body2" sx={{ fontWeight: 700 }}>
              {geminiResult.summary}
            </Typography>
            <Typography variant="caption" color="text.secondary">
              {t("Exit IP")}: {geminiResult.exit_ip || "--"} ·{" "}
              {t("Cloudflare Region")}: {geminiResult.exit_loc || "--"} · Gemini:{" "}
              {geminiResult.gemini_region || geminiResult.gemini_status} · YouTube:{" "}
              {geminiResult.youtube_region || "--"} · {geminiResult.check_time}
            </Typography>
          </Box>
        </Alert>
      )}

      {unlockItems.length === 0 ? (
        <Box
          sx={{
            display: "flex",
            justifyContent: "center",
            alignItems: "center",
            height: "50%",
          }}
        >
          <BaseEmpty text={t("unlock.empty")} />
        </Box>
      ) : (
        <Grid container spacing={1.5}>
          {unlockItems.map((item) => {
            const geminiLabel = getGeminiFriendlyLabel(item);
            const statusText =
              geminiLabel ??
              (STATUS_LABEL_KEYS[item.status]
                ? t(STATUS_LABEL_KEYS[item.status])
                : item.status);
            const isLoading = loadingItems.includes(item.name);

            return (
              <Grid item xs={12} sm={6} md={4} key={item.name}>
                <Card
                  variant="outlined"
                  sx={{
                    height: "100%",
                    borderRadius: 2,
                    borderLeft: `4px solid ${getStatusBorderColor(item.status)}`,
                    backgroundColor: isDark ? "#282a36" : "#ffffff",
                    position: "relative",
                    overflow: "hidden",
                    "&:hover": {
                      backgroundColor: isDark
                        ? alpha(theme.palette.primary.dark, 0.05)
                        : alpha(theme.palette.primary.light, 0.05),
                    },
                    display: "flex",
                    flexDirection: "column",
                  }}
                >
                  <Box sx={{ p: 1.3, flex: 1 }}>
                    <Box
                      sx={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        mb: 0.75,
                      }}
                    >
                      <Box sx={{ display: "flex", alignItems: "center", gap: 0.75 }}>
                        <Typography
                          variant="subtitle1"
                          sx={{
                            fontWeight: 600,
                            fontSize: "1rem",
                            color: "text.primary",
                          }}
                        >
                          {item.name}
                        </Typography>
                        {item.name === "Gemini" && (
                          <Chip
                            size="small"
                            variant="outlined"
                            color="primary"
                            label={t("unlock.chinaTag")}
                            sx={{ height: 18, fontSize: "0.65rem" }}
                          />
                        )}
                      </Box>
                      <Tooltip title={t("Test")}>
                        <span>
                          <Button
                            size="small"
                            variant="outlined"
                            color="primary"
                            disabled={isLoading || isCheckingAll}
                            sx={{
                              minWidth: "32px",
                              width: "32px",
                              height: "32px",
                              borderRadius: "50%",
                              p: 0,
                            }}
                            onClick={() => void checkSingleMedia(item.name)}
                          >
                            <RefreshRounded
                              sx={{
                                fontSize: "1.1rem",
                                animation: isLoading
                                  ? "spin 1s linear infinite"
                                  : "none",
                                "@keyframes spin": {
                                  "0%": { transform: "rotate(0deg)" },
                                  "100%": { transform: "rotate(360deg)" },
                                },
                              }}
                            />
                          </Button>
                        </span>
                      </Tooltip>
                    </Box>

                    <Box
                      sx={{
                        display: "flex",
                        alignItems: "center",
                        flexWrap: "wrap",
                        gap: 1,
                      }}
                    >
                      <Chip
                        label={statusText}
                        color={getStatusColor(item.status)}
                        size="small"
                        icon={getStatusIcon(item.status)}
                        sx={{
                          fontWeight:
                            item.status === "Pending" ? "normal" : "bold",
                        }}
                      />

                      {item.region && (
                        <Chip
                          label={item.region}
                          size="small"
                          variant="outlined"
                          color="info"
                        />
                      )}
                    </Box>
                  </Box>

                  <Divider
                    sx={{
                      borderStyle: "dashed",
                      borderColor: alpha(theme.palette.divider, 0.2),
                      mx: 1,
                    }}
                  />

                  <Box sx={{ px: 1.5, py: 0.35 }}>
                    <Typography
                      variant="caption"
                      sx={{
                        display: "block",
                        color: "text.secondary",
                        fontSize: "0.7rem",
                        textAlign: "right",
                      }}
                    >
                      {item.check_time || "-- --"}
                    </Typography>
                  </Box>
                </Card>
              </Grid>
            );
          })}
        </Grid>
      )}
    </BasePage>
  );
};

export default TestPage;
