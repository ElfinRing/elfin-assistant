"""Когда инструменты помощника могут выходить в интернет.

offline — никогда; on_request — только по прямой просьбе пользователя;
auto — поиск и чтение страниц по решению модели, скачивание только по просьбе.
Решение принимается по словам пользователя, а не по выбору модели.
"""

from __future__ import annotations

import json
import re

from . import chat_context, i18n

WEB_TOOLS = {"web_search", "web_fetch", "browser", "download_file"}

NO_REQUEST = ("включён режим «По запросу»: в интернет можно выходить только по прямой просьбе. "
              "Ответь без интернета и предложи пользователю попросить о поиске")
REFUSED = "пользователь просил обойтись без интернета"
NO_DOWNLOAD = "пользователь не просил скачивать файл. Не скачивай и при необходимости предложи это пользователю"

ASK_NOTE = "[Служебная пометка, не упоминай её. Пользователь просит поискать в интернете: вызови web_search.]"
AUTO_NOTE = ("[Служебная пометка, не упоминай её. Включён автопоиск. Если для ответа нужны свежие или точные сведения "
             "из интернета, сначала вызови web_search и укажи источники. Если ответ не зависит от текущих событий "
             "или касается дел самого пользователя, отвечай без поиска.]")
HOLD_NOTE = ("[Служебная пометка, не упоминай её. Включён режим «По запросу», а пользователь не просил искать в интернете. "
             "Не вызывай web_search, web_fetch и browser. Если для ответа нужны свежие сведения, скажи об этом "
             "и спроси, поискать ли в интернете.]")

_TLD = (r"com|org|net|ru|by|kz|ua|io|dev|info|edu|gov|ai|app|co|me|tv|uk|de|fr|pl|eu|us|xyz|tech|online|site|store|"
        r"pro|gg|fm|cc|рф|бел")
URL_RE = re.compile(rf"https?://\S+|\bwww\.\S+|(?<![\\/\w.@-])(?:[a-zа-я0-9-]+\.)+(?:{_TLD})\b(?![\\])")
LOCAL_PATH_RE = re.compile(r"[a-z]:[\\/]\S*|\\\\\S+|\S+\.(?:csv|tsv|xlsx?|xlsm|json|txt|md|docx?|log|py|exe|bat|ps1|ini|toml|ya?ml)\b")

OFF_RE = re.compile(
    r"без (?:интернета|сети|поиска)|не (?:ищи|искать|поищи|гугли|заходи|лезь|ходи|выходи|используй|надо искать|нужно искать)"
    r"[^.!?]{0,20}(?:интернет|сет[ьи]|гугл|онлайн)|не гугли|"
    r"without (?:the )?(?:internet|web|searching|googling)|(?:don'?t|do not|no need to|never) "
    r"(?:google|search|look|browse|go online|use the (?:internet|web))|no (?:web|internet) search")

# Просьба искать в интернете, названная прямо.
GOOGLE_RE = re.compile(
    r"\b(?:за|по)?гугл(?:и|ите|ить|ни|ани)\b|\b(?:по)?яндекс(?:ни|ани)\b|\bвеб-?поиск|"
    r"\b(?:google|bing|duckduckgo) (?:it|this|that|for)\b|(?:^|[,.!] ?|\b(?:please|and|you|just) )google\b(?! (?:is|was|docs|drive|chrome|maps))|"
    r"\bweb ?search\b|\bsearch (?:the )?(?:web|internet|net)\b|\b(?:look|search|find|check)(?: \w+){0,6} online\b|\bonline (?:search|for)\b|"
    r"\bbrowse (?:the )?(?:web|internet|for)\b|\blook (?:it |this |that )?up\b|\blook up\b")
NET_RE = re.compile(r"интернет|\bв (?:сети|инете|гугле|яндексе|вебе|поисковике)\b|\bиз (?:сети|инета|гугла)\b|\bчерез (?:гугл|яндекс|поисковик)|"
                    r"\bонлайн\b|\b(?:on|from|via|over|through|using|use|check) (?:the )?(?:internet|web|net|google|bing)\b|\bonline\b")
NET_ASK_RE = re.compile(
    r"найд|найти|ищи|искать|поиск|поищ|разыщ|отыщ|узна|посмотр|глян|провер|выясн|уточн|прочит|прочт|подбер|спрос|собер|"
    r"что (?:пишут|говорят|есть)|"
    r"\b(?:find|search|look|check|research|read|get|see|use|using|browse|dig|hunt|what (?:does|do|is|are))\b")

SITE_RE = re.compile(
    r"\b(?:веб-?)?сайт(?:а|е|у|ом|ы|ов|ах)?\b|\bвеб-?страниц|\b(?:по|эту|этой|данную|данной) ссылк|\bссылк[уаи]\b|"
    r"википеди|wikipedia|\bхабр|\bhabr\b|\bgithub|гитхаб|stackoverflow|stack overflow|\breddit|реддит|\bютуб|youtube|"
    r"\b(?:web ?site|site|web ?page|homepage|home page)\b|\b(?:this|that|the|following) (?:link|url)\b|\burl\b")
SITE_ASK_RE = re.compile(
    NET_ASK_RE.pattern + r"|зайд|зайти|заглян|перейд|перейти|откр|покаж|нажм|кликн|расскаж|перескаж|что |какой|какая|какие|сколько|где |"
    r"\b(?:go|visit|open|navigate|show|click|press|fetch|load|summar|tell|what|which|how|where|is there|are there)\b")
# Разговор о сайтах вообще, а не просьба открыть конкретный.
SITE_TALK_RE = re.compile(r"(?:как|how (?:do i|to|can i|should i)) (?:\w+ )?(?:сделать|создать|написать|сверстать|разработать|build|make|create|write|design|develop)|"
                          r"(?:сделай|создай|напиши|сверстай|разработай|make|create|build|write|design)(?: \w+){0,2} (?:сайт|website|web ?page|site)\b|"
                          r"что такое (?:сайт|ссылка|url)|what is an? (?:website|site|link|url)")

FIND_RE = re.compile(r"\b(?:найди|найдите|поищи|поищите|ищи|разыщи|отыщи|подыщи|подбери|разузнай)\b|"
                     r"\b(?:можешь|можете|можно|надо|нужно|хочу|помоги|прошу|давай)(?: \w+)? (?:найти|поискать|отыскать|подобрать)\b|"
                     r"(?:^|[,.;!?] ?|\b(?:please|and|then|you|just|now|also|to|me) )(?:find|search|research|hunt for|dig up)\b(?! out)")
LOCAL_RE = re.compile(
    r"файл|папк|каталог|директор|документ|на (?:моем |этом )?(?:компьютере|компе|пк|диске|рабочем столе|ноутбуке)|"
    r"в (?:загрузках|документах|окне|блокноте|тексте|таблице|списке|памяти|истории|чате|диалоге|коде|строке|массиве)|"
    r"приложени|установленн|окн[оае]|кнопк|процесс|ошибк\w* в|опечатк|отличи|корень|корни|производн|интеграл|уравнени|"
    r"значени|сумм|площад|периметр|объем|максимум|минимум|среднее|решени[ея] уравн|\bикс\b|\bx\b|=|"
    r"\b(?:files?|folders?|director(?:y|ies)|documents?|desktop|downloads|on (?:my|this) (?:computer|pc|laptop|drive|disk)|"
    r"in (?:my|this|the) (?:text|table|list|window|code|memory|history|chat|notes|string|array)|apps?|applications?|installed|"
    r"windows?|button|process|typos?|mistakes?|bugs?|differences?|roots?|derivative|integral|equation|value|sum|area|"
    r"perimeter|volume|average|maximum|minimum|my)\b|\bмо(?:й|я|е|и|ю|его|ей|их|ем)\b")
WEB_OBJECT_RE = re.compile(r"релиз|верси|новост|стать|рецепт|отзыв|обзор|инструкци|руководств|документаци|информаци|сведени|"
                           r"цен[уыа]|видео|фильм|книг|вакан|билет|\b(?:release|version|news|articles?|recipes?|reviews?|tutorials?|"
                           r"guides?|documentation|docs|info|information|prices?|videos?|movies?|books?|jobs?|tickets?)\b")

DOWNLOAD_RE = re.compile(
    r"\b(?:скачай|скачайте|скачивай|закачай|закачайте|выкачай|качни|скачнуть|загрузи|загрузите)\b|"
    r"\b(?:можешь|можете|можно|надо|нужно|хочу|помоги|прошу|давай|и|затем|потом|чтобы)(?: \w+)? (?:скачать|закачать|выкачать|загрузить)\b|"
    r"^(?:пожалуйста,? )?(?:скачать|закачать|загрузить)\b|"
    r"(?:^|[,.;!?] ?|\b(?:please|and|then|you|just|now|also|to|me|go) )download\b")
HOWTO_RE = re.compile(r"(?:как|how (?:do i|to|can i|does one|do you)|where (?:can i|to|do i)|где(?: можно)?)(?: \w+)? "
                      r"(?:скачать|загрузить|найти|поискать|download|find|search|look up|google)\b")
SAVE_RE = re.compile(r"\b(?:сохрани|сохранить|установи|установить|save|install|fetch|grab)\b")
KEEP_RE = re.compile(r"\b(?:сохрани|установи|save|install|fetch|grab) (?:его|ее|их|этот|эту|это|it|them|that|this)\b")

# Продолжение предыдущего хода, в котором уже работали с интернетом.
MORE_RE = re.compile(
    r"^(?:а |и |ну |теперь |тогда |еще |and |now |then |also |ok,? |okay,? )*(?:еще|дальше|далее|подробнее|продолж|назад|вернись|"
    r"открой|перейди|зайди|нажми|кликни|прочитай|прочти|пролистай|прокрути|введи|выбери|покажи|уточни|проверь|поищи|найди|"
    r"more|next|continue|go on|go back|back|open|click|press|read|scroll|type|enter|select|choose|show|check|tell me more|"
    r"elaborate|dig deeper|keep)\b|"
    r"\b(?:перв|втор|трет|четверт|пят|последн|следующ)\w* (?:ссылк|результат|источник|стать|вариант|пункт)|"
    r"\b(?:first|second|third|fourth|fifth|last|next|previous) (?:link|result|source|article|one|option|item|page)\b|"
    r"\b(?:там|на этой странице|в этой статье|источник\w*|there|on (?:this|that) page|in (?:this|that) article|sources?)\b")
YES_RE = re.compile(r"^(?:да|ага|угу|давай|конечно|можно|хорошо|ок|окей|поищи|ищи|проверь|узнай|посмотри|сделай|"
                    r"yes|yeah|yep|sure|ok|okay|please|go ahead|do it|do that|search|check|look)\b")
OFFER_RE = re.compile(r"интернет|в сети|поиск|поискать|найти|искать|поищу|\bfind\b|check online|internet|the web|online|search|look (?:it |this |that )?up")

FRESH_RE = re.compile(
    r"новост|погод|курс (?:доллар|евро|валют|рубл|биткоин|юан|фунт|акци)|котировк|биткоин|криптовалют|"
    r"сколько (?:сейчас )?сто[ия]т|стоимост|\bцен[аыуе]\b|поч[её]м|"
    r"последн\w* (?:\w+ )?(?:верси|релиз|обновлен|событи|матч|игр|выпуск|данн)|(?:свеж|актуальн|текущ|нынешн)\w* (?:верси|релиз|данн|информац|курс|цен|президент|глав|ситуац|состояни)|"
    r"что нового|что (?:сейчас )?происходит|что случилось|что произошло|кто (?:сейчас|выиграл|победил|возглавляет|руководит)|"
    r"кто (?:президент|премьер|мэр|глава|директор|гендиректор)|когда (?:выйдет|выходит|вышел|вышла|состоится|будет|начнется|матч|играет)|"
    r"дата выхода|расписание (?:поезд|рейс|автобус|матч|сеанс|электрич)|результат\w* (?:матч|выбор|игр)|счет матча|"
    r"(?:сегодня|вчера|на этой неделе|в этом (?:месяце|году)) (?:в мире|произош|случил)|"
    r"\bnews\b|\bheadlines\b|\bweather\b|\bforecast\b|exchange rate|stock price|share price|\bbitcoin\b|\bcrypto|"
    r"how much (?:is|are|does|do) (?![\d(])|\bprices? of\b|\bcost of\b|(?:latest|newest|current|recent|upcoming) (?:\w+ )?(?:version|release|update|events?|price|rate|president|ceo|champion|score|model|stable)|"
    r"what'?s new|what(?:'s| is) happening|what happened|who (?:won|is winning|leads|runs|is (?:the )?(?:current )?(?:president|prime minister|mayor|ceo|head|leader|champion))|"
    r"when (?:is|does|will|did) .{0,40}(?:come out|coming out|release|launch|start|play|happen)|release date|"
    r"(?:election|match|game) results?|score of|\b(?:today|yesterday|this week) in\b")
PERSONAL_RE = re.compile(r"\b(?:мой|моя|мое|мои|моего|моей|моих|у меня|мне надо|my|i have)\b")


def _norm(text: str) -> str:
    return " ".join(str(text or "").lower().replace("ё", "е").replace("’", "'").split())


def _bare(t: str) -> str:
    for w in sorted(i18n.wake_words(), key=len, reverse=True):
        t = re.sub(rf"^(?:(?:эй|hey|ok|okay),? )?{re.escape(w)}(?!\w)[\s,!.:]*", "", t)
    return re.sub(r"^(?:(?:пожалуйста|please|слушай|слушай-ка|ну)[\s,]+)+", "", t)


def _pack(t: str, key: str) -> bool:
    return i18n.localized() and i18n.mentions(t, key)


def opens_web(command: str) -> bool:
    """Запуск программы со ссылкой тоже выводит в интернет."""
    return bool(re.search(r"https?://|(?:^|[\s\"'=])www\.", (command or "").lower()))


def refused(text: str) -> bool:
    return bool(OFF_RE.search(_norm(text)))


def wants_download(text: str) -> bool:
    t = _bare(_norm(text))
    if not t or refused(t):
        return False
    t = HOWTO_RE.sub(" ", t)
    if DOWNLOAD_RE.search(t) or _pack(t, "web_download"):
        return True
    return bool(URL_RE.search(t) and SAVE_RE.search(t))


def wants_search(text: str) -> bool:
    """Пользователь прямо просит поискать в интернете."""
    t = _bare(_norm(text))
    if not t or refused(t):
        return False
    t = HOWTO_RE.sub(" ", t)
    if GOOGLE_RE.search(t) or _pack(t, "web_search"):
        return True
    return bool(NET_RE.search(t) and NET_ASK_RE.search(t))


def wants_site(text: str) -> bool:
    t = _bare(_norm(text))
    if not t or refused(t):
        return False
    if _pack(t, "web_site"):
        return True
    clean = LOCAL_PATH_RE.sub(lambda m: m.group(0) if "://" in m.group(0) else " ", t)
    url = URL_RE.search(clean)
    if url:
        # Одна ссылка без слов — тоже просьба её открыть.
        return bool(SITE_ASK_RE.search(clean) or len(clean.split()) <= 3)
    return bool(SITE_RE.search(clean) and SITE_ASK_RE.search(clean) and not SITE_TALK_RE.search(clean))


def wants_find(text: str) -> bool:
    """«Найди …» без указания на файлы и другие местные вещи."""
    t = HOWTO_RE.sub(" ", _bare(_norm(text)))
    if not t or refused(t) or not FIND_RE.search(t):
        return False
    if LOCAL_PATH_RE.search(t):
        return False
    if LOCAL_RE.search(t):
        return bool(WEB_OBJECT_RE.search(t) and not re.search(r"файл|папк|компьютер|диске|\bfiles?\b|\bfolders?\b|computer", t))
    return True


def needs_fresh(text: str) -> bool:
    t = _norm(text)
    if len(t) > 600 or LOCAL_PATH_RE.search(t) or refused(t):
        return False
    return bool((FRESH_RE.search(t) or _pack(t, "web_fresh")) and not PERSONAL_RE.search(t))


def _used(turn: list[dict]) -> set[str]:
    out = set()
    for call, res in chat_context.turn_calls(turn):
        name = (call.get("function") or {}).get("name", "")
        if name not in WEB_TOOLS:
            continue
        try:
            data = json.loads(res.get("content") or "{}")
        except (TypeError, ValueError):
            continue
        if isinstance(data, dict) and data.get("detail") not in (NO_REQUEST, NO_DOWNLOAD, REFUSED, "сеть выключена"):
            out.add(name)
    return out


def _direct(text: str) -> tuple[bool, bool]:
    down = wants_download(text)
    return down or wants_search(text) or wants_site(text) or wants_find(text), down


class Access:
    """Разрешения на выход в сеть в одном ходе."""

    def __init__(self, text: str = "", history: list | None = None, followup: bool = False) -> None:
        self.text = text or ""
        self.refused = refused(self.text)
        self.web, self.download = _direct(self.text)
        self.granted: set[str] = set()  # инструменты из одобренного способа
        self.skill = False  # выполняется навык, о котором просил пользователь
        if self.refused:
            return
        turns = chat_context.split_turns(history or [])
        if not turns:
            return
        last = turns[-1]
        t = _bare(_norm(self.text))
        before = str(last[0].get("content") or "")
        used = _used(last)
        if followup or chat_context.turn_interrupted(last):
            web, down = _direct(before)
            self.web = self.web or web or bool(used)
            self.download = self.download or down
            return
        if used and (MORE_RE.search(t) or (len(t.split()) <= 8 and re.match(r"(?:а|and|what about|how about) ", t) and t.endswith("?"))):
            self.web = True
        if used and not self.download and KEEP_RE.search(t):
            self.web = self.download = True
        answer = _norm(chat_context.turn_answer(last))
        if not used and len(t.split()) <= 6 and YES_RE.search(t) and "?" in answer[-300:] and OFFER_RE.search(answer[-300:]):
            self.web = True

    def grant(self, tools) -> None:
        self.granted |= set(tools) & WEB_TOOLS

    def explicit(self, tool: str) -> bool:
        if self.skill or tool in self.granted:
            return True
        if tool == "download_file":
            return self.download
        return self.web or bool(self.granted)

    def check(self, mode: str, tool: str) -> str:
        """Пустая строка, если можно, иначе причина отказа."""
        if mode == "offline":
            return "сеть выключена"
        if self.explicit(tool):
            return ""
        if self.refused:
            return REFUSED
        if tool == "download_file":
            return NO_DOWNLOAD
        if mode == "auto":
            return ""
        return NO_REQUEST

    def forces(self, mode: str) -> bool:
        return mode != "offline" and wants_search(self.text)

    def note(self, mode: str) -> str:
        if mode == "offline" or self.refused or self.granted:
            return ""
        if wants_search(self.text) and not wants_site(self.text) and not self.download:
            return ASK_NOTE
        if self.web or not needs_fresh(self.text):
            return ""
        return AUTO_NOTE if mode == "auto" else HOLD_NOTE
