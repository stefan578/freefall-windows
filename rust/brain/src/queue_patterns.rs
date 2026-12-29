// Generated verbatim from src/freefall/tasks/queue.py; named captures become numbered captures.
pub const ITEM: &str = r###"^\s*(?:\d{1,2}[.)]|[-*•])\s+(\S.*?)\s*$"###;
pub const BOX: &str = r###"^\[([ xX])\]\s+(\S.*)$"###;
pub const HEADING: &str = r###"^\s*(?:please[,\s]+)?(?:(?:do|run)\s+(?:these|the following)(?:\s+(?:tasks|things))?|(?:my\s+)?(?:tasks|to-?dos|todo list|to do list))(?:\s+(?:in order|one (?:after|by) (?:another|one)|for me))?\s*:\s*$"###;
pub const KEEP_GOING: &str = r###"^\s*(?:please[,\s]+)?(?:keep going|continue|carry on|go on|(?:do not|don'?t|never) stop)(?:\s+even)?\s+(?:if|when|on|after)(?:\s+(?:one|a task|any task|one of them|any of them|a step|any|anything|something|it))?\s+(?:fails?|failed|errors?|failures?|goes wrong|is refused|gets refused|refusals?)[\s.!]*$"###;
pub const CJK_HEADING: &str = r###"(?:任务清单|任务列表|任務清單|任務列表|タスク一覧|タスクリスト)\s*[:：]"###;
pub const CJK_ITEM: &str = r###"(?:（((?:[0-9０-９]{1,2}|[一二三四五六七八九十]{1,2}))）|((?:[0-9０-９]{1,2}|[一二三四五六七八九十]{1,2}))[、．.）)])\s*(\S.*)"###;
pub const CJK_DEPENDENCY: &str = r###"^(?:如果|若|假如|仅当|僅當|只有|除非|否则|否則|然后|然後|才|もし|ただし)|[后後]\s*(?:[,，、;；]|$|再|才|请|請|方可|发[送给]|發[送給]|下单|下單|に)|[时時]\s*(?:才|のみ|だけ|[,，、])|的[话話](?:[,，、]|就|才|$)|方可|前(?:请勿|請勿|不要|不得|不能)|場合|たら|なら|れば|てから|までは|\b(?:if|unless|when|then|otherwise)\b"###;
pub const CJK_REFERENCE: &str = r###"下列|如下|下記|上記|原样|原樣|上一[行条條项項]|前の行|(?:下面|[后後]面|以下)的?\s*[0-9０-９一二三四五六七八九十两兩]{1,2}\s*[点點](?![钟鐘半整0-9０-９])|(?:下面|[后後]面|以下|次の|下の)(?:的|の)?\s*(?:[0-9０-９一二三四五六七八九十两兩]{1,2}\s*)?(?:[行句条條项項段文]|内容|內容|テキスト|リスト|$)"###;
pub const HAN_NUMBERS: &[(&str, usize)] = &[
    ("一", 1),
    ("二", 2),
    ("三", 3),
    ("四", 4),
    ("五", 5),
    ("六", 6),
    ("七", 7),
    ("八", 8),
    ("九", 9),
    ("十", 10),
    ("十一", 11),
    ("十二", 12),
    ("十三", 13),
    ("十四", 14),
    ("十五", 15),
    ("十六", 16),
    ("十七", 17),
    ("十八", 18),
    ("十九", 19),
    ("二十", 20),
];
