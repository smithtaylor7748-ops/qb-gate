import { useIsMac } from "../../lib/platform";
/**
 * 安全项的小窗。**全局只挂一份**，在 `Shell` 里。
 *
 * 总览的评分四格、门禁读数、纯净度爆红卡、GPT 那侧的「门禁范围」，
 * 点下去都开这一个 —— 谁都不用自己端一份状态，也不跳页。
 * 跟 `AccountDialogs` 的 `requestSwitch` 是同一个套路：
 * 谁想开就喊一声 `openSecurity(id)`。
 *
 * 窗里是**完整正文**（`objects.tsx` 的 `ObjectDetail`），不是精简版：
 * 小窗里少写一句话，就等于逼人再跳一次页去看全的。
 */
import { useSession } from "../../lib/store";
import { Modal } from "../../ui";
import { OBJECTS, ObjectAction, ObjectDetail, type ObjectId } from "./objects";
import Ipv6Panel from "./Ipv6Panel";
import { SHEET_KEY } from "./sheetState";

export { openSecurity } from "./sheetState";

export default function SecuritySheet() {
  const mac = useIsMac();
  const [open, setOpen] = useSession<ObjectId | null>(SHEET_KEY, null);
  const current = OBJECTS.find((o) => o.id === open);
  return (
    <Modal
      open={current !== undefined}
      onClose={() => setOpen(null)}
      size="wide"
      headerActions={
        current?.id === "purity" && !mac ? <Ipv6Panel /> : undefined
      }
      title={
        current ? (
          <span className="qb-modal-title">
            {current.name}
            <small>{current.sub}</small>
          </span>
        ) : (
          ""
        )
      }
      footer={current ? <ObjectAction id={current.id} /> : undefined}
    >
      {current && <ObjectDetail id={current.id} />}
    </Modal>
  );
}
