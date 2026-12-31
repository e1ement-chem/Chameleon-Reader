// SPDX-License-Identifier: AGPL-3.0-only
// Modified for Chameleon Reader by e1ement-chem, 2027-01-01.
// Chameleon: private, reusable So Novel worker. Protocol output is UTF-8 JSON Lines.
// Links to So Novel v1.12.1 (https://github.com/freeok/so-novel), GNU AGPL v3.
// No HTTP listener, console UI, interactive prompts, or embedded credentials.
import cn.hutool.json.JSONObject;
import cn.hutool.json.JSONUtil;
import com.pcdd.sonovel.core.AppConfigLoader;
import com.pcdd.sonovel.core.ChapterRenderer;
import com.pcdd.sonovel.core.HtmlExtractor;
import com.pcdd.sonovel.model.AppConfig;
import com.pcdd.sonovel.model.Chapter;
import com.pcdd.sonovel.model.ContentType;
import com.pcdd.sonovel.model.Rule;
import com.pcdd.sonovel.utils.CrawlUtils;
import com.pcdd.sonovel.utils.SourceUtils;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.RequestBody;
import okhttp3.Response;
import org.jsoup.Jsoup;
import org.jsoup.nodes.Document;
import org.jsoup.nodes.Element;
import org.jsoup.select.Elements;
import java.io.*;
import java.net.*;
import java.nio.file.*;
import java.nio.channels.*;
import java.nio.ByteBuffer;
import java.security.MessageDigest;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.ReentrantLock;
import java.util.regex.*;
import static java.nio.charset.StandardCharsets.UTF_8;

public final class Bridge {
    private static final boolean TEST = Boolean.getBoolean("chameleon.fixture");
    private static final String RULE_DIGEST = "fd95acc52af3b2ea4ad77e640176fdf32758f43c63881ba21a64e8b7d10b30de";
    private static final int MAX_PAGE = 6*1024*1024;
    private static final int MAX_CHAPTERS = 50_000;
    private static final int MAX_PARALLEL = 100;
    private static final long FILE_TTL = TimeUnit.MINUTES.toMillis(5);
    private static final int MAX_DIRECTORY = 8 * 1024 * 1024;
    private static final Map<Integer,Bridge> SOURCES = new HashMap<>();
    private static final ExecutorService AHEAD = Executors.newSingleThreadExecutor();
    private static final Path CACHE = Path.of("toc");
    private static final PrintStream OUT = new PrintStream(new FileOutputStream(FileDescriptor.out), true, UTF_8);
    private static final OkHttpClient CLIENT = new OkHttpClient.Builder()
        .connectionPool(new okhttp3.ConnectionPool(MAX_PARALLEL,30,TimeUnit.SECONDS))
        .proxy(Proxy.NO_PROXY).followRedirects(false).followSslRedirects(false)
        .retryOnConnectionFailure(false).connectTimeout(6, TimeUnit.SECONDS)
        .readTimeout(12, TimeUnit.SECONDS).callTimeout(18, TimeUnit.SECONDS).build();

    private static final class Refusal extends IOException {
        private static final long serialVersionUID = 1L;
        Refusal(String msg) { super(msg); }
    }

    private static synchronized void send(String kind, Object... fields) {
        JSONObject out = JSONUtil.createObj();
        out.set("kind", kind);
        for (int i=0; i<fields.length; i+=2) out.set((String)fields[i],fields[i+1]);
        OUT.println("@SONOVEL@" + out);
        if (OUT.checkError()) System.exit(2);
    }

    private static boolean empty(String s) { return s==null || s.isBlank(); }
    private static String clean(String s) {
        return s == null ? "" : s.replaceAll("[\\p{Cntrl}]+"," ").strip();
    }
    private static String text(Element node, String selector) {
        return clean(HtmlExtractor.extract(node, selector));
    }

    public static void main(String[] args) {
        // Only protocol frames may leave this process. Never print raw source pages.
        PrintStream mute = new PrintStream(OutputStream.nullOutputStream(), true, UTF_8);
        System.setOut(mute);
        System.setErr(mute);
        int status=1;
        try (BufferedReader input=new BufferedReader(new InputStreamReader(System.in, UTF_8))) {
            Path work=Path.of("").toAbsolutePath().normalize();
            System.setProperty("config.file",work.resolve("config.ini").toString());
            checkRules(work.resolve("rules/main.json"));
            AppConfig cfg=AppConfigLoader.APP_CONFIG;
            if(!"main.json".equals(cfg.getActiveRules()) || cfg.getProxyEnabled()!=0
                    || cfg.getWebEnabled()!=0 || !empty(cfg.getCfBypass()) || cfg.getAutoUpdate()!=0)
                throw new Refusal("请还原随包提供的书源配置");
            Files.createDirectories(CACHE);
            for(Rule rule:SourceUtils.getActivatedRules()) {
                if(allowed(rule)) SOURCES.put(rule.getId(),new Bridge(rule));
            }
            // Rust owns the process and the idle timeout. An error belongs to one
            // request, so a failed chapter cannot poison the next search.
            for(String line; (line=input.readLine())!=null;) {
                status=1;
                try {
                    if(line.isEmpty() || line.length()>131_072) throw new Refusal("请求格式不正确");
                    handle(JSONUtil.parseObj(line));
                    send("done");
                    status=0;
                } catch (Exception | LinkageError ex) {
                    error(ex);
                }
            }
        } catch (Exception | LinkageError ex) {
            error(ex);
        } finally {
            AHEAD.shutdownNow();
            CLIENT.dispatcher().cancelAll();
        }
        System.exit(status);
    }

    private static void error(Throwable ex) {
        if(ex instanceof Refusal) send("error","message",ex.getMessage());
        else if(ex instanceof IOException) send("error","message","书源连接失败或文件无法写入，请重试");
        else send("error","message","书源响应格式有变化，请更换来源");
    }

    private static Bridge source(int id) throws Refusal {
        Bridge worker=SOURCES.get(id);
        if(worker==null) throw new Refusal("未找到对应书源");
        return worker;
    }

    private static void handle(JSONObject request) throws Exception {
        int sid=request.getInt("sourceId",0);
        String op=request.getStr("op","");
        switch(op) {
            case "search" -> {
                String term=request.getStr("term","").strip();
                if (term.isEmpty() || term.length()>240) throw new Refusal("请输入书名或作者");
                search(sid,term);
            }
            case "metadata" -> metadata(request);
            case "toc" -> {
                Bridge src=source(sid);
                Directory d=src.directory(src.same(request.getStr("url","")));
                // Bound the size of individual IPC frames even on long works.
                for(int start=0;start<d.chapters.size();start+=128) {
                    List<String> names=new ArrayList<>();
                    for(int i=start;i<Math.min(start+128,d.chapters.size());i++)
                        names.add(d.chapters.get(i).getTitle());
                    send("toc","start",start,"titles",names,"total",d.chapters.size());
                }
            }
            case "preview", "download" -> {
                Bridge worker=source(sid);
                URI book=worker.same(request.getStr("url",""));
                worker.read(book,op.equals("download"),request.getInt("chapter",0));
            }
            default -> throw new Refusal("不支持的操作");
        }
    }

    private static void metadata(JSONObject request) throws Exception {
        var items=request.getJSONArray("items");
        if(items==null) {
            describe(request);
            return;
        }
        if(items.size()>20) throw new Refusal("一次最多查询 20 条");
        if(items.isEmpty()) return;
        try (ExecutorService parallel=Executors.newFixedThreadPool(Math.min(6,items.size()))) {
            List<Future<?>> jobs=new ArrayList<>();
            for(int i=0;i<items.size();i++) {
                JSONObject item=items.getJSONObject(i);
                if(item==null) throw new Refusal("缺少书目信息");
                jobs.add(parallel.submit(()->describe(item)));
            }
            for(Future<?> job:jobs) job.get();
        }
    }

    private static void describe(JSONObject item) {
        int id=item.getInt("sourceId",0);
        String url=item.getStr("url","");
        int total=0;
        String size="",latest="";
        try {
            Bridge src=source(id);
            Directory info=src.directory(src.same(url));
            total=info.chapters.size();
            size=info.size;
            latest=info.chapters.getLast().getTitle();
        } catch(Exception | LinkageError ignored) {
            // Unknown metadata is not a failed search or a zero-length book.
        }
        send("metadata","sourceId",id,"url",url,"total",total,"size",size,"latest",latest);
    }

    private static void checkRules(Path path) throws Exception {
        byte[] bytes=Files.readAllBytes(path);
        if(TEST) {
            String doc=new String(bytes,UTF_8);
            if (doc.contains("@") || doc.contains("\\") || JSONUtil.parseArray(doc).size()!=1)
                throw new Refusal("本地样书规则无效");
        } else {
            String actual=HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes));
            if(!actual.equals(RULE_DIGEST)) throw new Refusal("书源文件与当前版本不一致，请重新解压");
        }
    }

    private static boolean allowed(Rule r) {
        if (r.isDisabled() || r.isNeedProxy() || r.getSearch()==null || r.getSearch().isDisabled()
                || r.getBook()==null || r.getToc()==null || r.getChapter()==null) return false;
        URI u=URI.create(r.getUrl());
        return TEST ? "127.0.0.1".equals(u.getHost()) && "http".equals(u.getScheme()) && u.getPort()>0
                    : "https".equals(u.getScheme()) && u.getHost()!=null && u.getPort()==-1;
    }

    private final Rule rule;
    private final URI origin;
    private final AppConfig config;
    private final int concurrency;
    private final long interval;
    private final Object[] cacheLocks=new Object[32];
    private final ReentrantLock dispatch = new ReentrantLock(true);
    private final AtomicInteger requests = new AtomicInteger();
    private int cursor;
    private final ArrayBlockingQueue<ChapterRenderer> renderers;
    private ChapterRenderer renderer() {
        AppConfig copy=AppConfigLoader.loadConfig();
        copy.setSourceId(rule.getId());
        copy.setExtName("txt");
        return new ChapterRenderer(copy);
    }

    private Bridge(Rule item) {
        rule=item;
        origin=URI.create(rule.getUrl());
        config=AppConfigLoader.loadConfig();
        config.setSourceId(rule.getId());
        config.setExtName("txt");
        Arrays.setAll(cacheLocks, i->new Object());
        Integer declared=rule.getCrawl()==null?null:rule.getCrawl().getConcurrency();
        int max=config.getConcurrency()>0?config.getConcurrency():MAX_PARALLEL;
        if(declared!=null && declared>0) max=Math.min(max,declared);
        concurrency=Math.min(MAX_PARALLEL,max);
        // The upstream setting is a delay per worker. Spread starts across
        // available slots and avoid launching a whole batch in one burst.
        Integer min=rule.getCrawl()==null?null:rule.getCrawl().getMinInterval();
        long ms=min==null?config.getMinInterval():min;
        interval=Math.max(0,(ms+concurrency-1)/concurrency);
        int renderParallelism=Math.min(4,Math.max(1,Runtime.getRuntime().availableProcessors()));
        renderers=new ArrayBlockingQueue<>(renderParallelism);
        for(int i=0;i<renderParallelism;i++) renderers.add(renderer());
    }

    private URI same(String value) throws Refusal {
        if(empty(value) || value.length()>4096) throw new Refusal("来源链接无效");
        URI u;
        try { u=origin.resolve(value.strip()).normalize(); }
        catch (IllegalArgumentException e) { throw new Refusal("来源链接无效"); }
        if (!origin.getHost().equalsIgnoreCase(u.getHost()) || !origin.getScheme().equalsIgnoreCase(u.getScheme())
                || u.getPort()!=origin.getPort() || u.getRawUserInfo()!=null || u.getRawFragment()!=null)
            throw new Refusal("链接不属于当前书源");
        return u;
    }

    // Metadata and foreground use two JVMs, but share one per-source request
    // budget. Windows releases these locks automatically if a worker is stopped.
    private static FileLock trySlot(FileChannel file,long pos,long len) throws IOException {
        try {return file.tryLock(pos,len,false);}
        catch(OverlappingFileLockException busy) {return null;}
    }

    private long reserve(FileChannel file,long spacing,long cooldown) throws IOException,InterruptedException {
        while(true) {
            try(FileLock record=trySlot(file,0,16)) {
                if(record!=null) {
                    long now=System.currentTimeMillis();
                    ByteBuffer state=ByteBuffer.allocate(16);
                    int read=file.read(state,0);
                    long next=read==16?state.getLong(0):0;
                    long blocked=read==16?state.getLong(8):0;
                    if(cooldown>0) blocked=Math.max(blocked,now+cooldown);
                    else if(blocked>now) throw new Refusal("书源暂时限制请求，请稍后再试");
                    else if(next>now && next-now<=3000) return next-now;
                    // Keep a monotone budget even when the Windows timer wakes
                    // late. Catch up at most one tick, without queuing idle credit.
                    long lag=spacing<16?Math.min(16,spacing*(concurrency-1)):0;
                    long from=next==0||next>now?now:Math.max(next,now-lag);
                    state.clear().putLong(from+spacing).putLong(blocked).flip();
                    while(state.hasRemaining()) file.write(state,state.position());
                    return 0;
                }
            }
            Thread.sleep(4);
        }
    }

    private FileChannel beginRequest() throws IOException,InterruptedException {
        // Do not make every chapter task contend for the shared lock while
        // waiting on the same next-start timer.
        dispatch.lockInterruptibly();
        try {return allocateSlot();}
        finally {dispatch.unlock();}
    }

    private FileChannel allocateSlot() throws IOException,InterruptedException {
        Path budget=CACHE.resolve("source-"+rule.getId()+".gate");
        FileChannel file=FileChannel.open(budget,StandardOpenOption.CREATE,
            StandardOpenOption.READ,StandardOpenOption.WRITE);
        try {
            while(true) {
                if(Thread.interrupted()) throw new InterruptedException();
                long pause=2;
                for(int offset=0;offset<concurrency;offset++) {
                    int i=(cursor+offset)%concurrency;
                    FileLock lease=trySlot(file,16+i,1);
                    if(lease==null) continue;
                    long delay=reserve(file,interval,0);
                    if(delay==0) {
                        cursor=(i+1)%concurrency;
                        requests.incrementAndGet();
                        return file;
                    }
                    lease.release();
                    pause=delay;
                    break;
                }
                Thread.sleep(pause);
            }
        } catch(Exception e) {
            file.close();
            throw e;
        }
    }

    private static long retryAfter(String value) {
        if(value!=null) {
            try {
                long seconds=Long.parseLong(value);
                if(seconds>0) return TimeUnit.SECONDS.toMillis(seconds);
            } catch(NumberFormatException ignored) {}
            try {
                long limit=java.time.ZonedDateTime.parse(value,java.time.format.DateTimeFormatter.RFC_1123_DATE_TIME)
                    .toInstant().toEpochMilli();
                return Math.max(60_000L,limit-System.currentTimeMillis());
            } catch(java.time.DateTimeException ignored) {}
        }
        return 60_000L;
    }

    private Document fetch(URI uri, RequestBody post) throws IOException,InterruptedException {
        for(int redirects=0;redirects<=3;redirects++) {
            Request.Builder req=new Request.Builder().url(uri.toString())
                .header("User-Agent","Chameleon-Reader/1.0 (So Novel reader)")
                .header("Accept","text/html,application/xhtml+xml");
            if(post!=null) req.post(post);
            try (FileChannel budget=beginRequest();
                 Response response=CLIENT.newCall(req.build()).execute()) {
                if(response.isRedirect()) {
                    String location=response.header("Location");
                    if(empty(location)) throw new Refusal("书源跳转无效");
                    uri=same(uri.resolve(location).toString());
                    if(response.code()!=307 && response.code()!=308) post=null;
                    continue;
                }
                if(response.code()==429 || response.code()==503 && response.header("Retry-After")!=null) {
                    reserve(budget,0,retryAfter(response.header("Retry-After")));
                    throw new Refusal("书源暂时限制请求，请稍后再试");
                }
                if(response.code()==451 || response.code()==403 || response.code()==401)
                    throw new Refusal("该书源未允许本次访问");
                if(!response.isSuccessful() || response.body()==null)
                    throw new Refusal("书源暂不可用");
                byte[] bytes=response.body().byteStream().readNBytes(MAX_PAGE+1);
                if(bytes.length==0 || bytes.length>MAX_PAGE) throw new Refusal("页面长度异常");
                var mime=response.body().contentType();
                if(mime!=null && !mime.subtype().contains("html") && !"text".equals(mime.type()))
                    throw new Refusal("书源没有返回网页");
                String charset=mime!=null && mime.charset()!=null ? mime.charset().name() : null;
                Document doc=Jsoup.parse(new ByteArrayInputStream(bytes),charset,uri.toString());
                if(CrawlUtils.hasCf(doc) || doc.selectFirst("input[type=password]")!=null
                        || doc.title().matches(".*(验证码|安全验证|访问受限|请登录|人机验证|拒绝访问|429 Too Many).*"))
                    throw new Refusal("该书源需要登录或验证");
                return doc;
            }
        }
        throw new Refusal("书源跳转次数过多");
    }

    private static void search(int sid,String term) throws Exception {
        List<Bridge> selected=sid==0?List.copyOf(SOURCES.values()):List.of(source(sid));
        if(selected.isEmpty()) throw new Refusal("当前没有可用的 HTTPS 书源");
        int succeeded=0;
        try (ExecutorService pool=Executors.newFixedThreadPool(selected.size())) {
            List<Future<Boolean>> jobs=new ArrayList<>();
            for (Bridge item:selected) {
                jobs.add(pool.submit(()->{
                    item.find(term);
                    return true;
                }));
            }
            for(Future<Boolean> task:jobs) {
                try { if(task.get()) succeeded++; }
                catch(ExecutionException e) {
                    if(selected.size()==1 && e.getCause() instanceof Refusal reason) throw reason;
                }
            }
        }
        if(succeeded==0) throw new Refusal("书源暂无响应，请稍后再试");
    }

    private static final Pattern LENGTH=Pattern.compile(
        "(?iu)(?:字数|篇幅|大小|字數|全文|总计|共)\\s*[:：]?\\s*([\\d,]+(?:\\.\\d+)?\\s*(?:(?:亿|万|億|萬|千)?\\s*字|[kmgt]i?b|[万萬亿億千]))"
        +"|(?<![\\d.,])([\\d,]+(?:\\.\\d+)?\\s*(?:[万萬亿億千]?字|[kmgt]i?b))(?![段符])");
    private static final Pattern TOTAL=Pattern.compile(
        "(?:全书共|共有|共计|合计|全文共|总计|共|总章节数|章节数|总章数|章節數|总章回)\\s*[:：]?\\s*(\\d{1,6})\\s*(?:个)?(?:章|回)");
    private static final Pattern NUMBER=Pattern.compile("\\d[\\d,]*(?:\\.\\d+)?(?:[万萬亿億千])?");
    private static String units(String value) {
        String compact=value.replaceAll("\\s+","");
        if(compact.isEmpty() || compact.length()>30) return "";
        return NUMBER.matcher(compact).matches()?compact+"字":compact;
    }

    private static String size(Element row,String rule) {
        if(!empty(rule)) {
            String raw=text(row,rule);
            if(NUMBER.matcher(raw).matches()) return units(raw);
            Matcher match=LENGTH.matcher(raw);
            if(match.find()) return units(match.group(1)!=null?match.group(1):match.group(2));
        }
        for(Element item:row.select("meta[property$=word_count],meta[property$=wordCount],meta[itemprop=wordCount],meta[name=wordCount],.word-count,.wordCount,.words,.wordcount")) {
            String value=clean(item.hasAttr("content")?item.attr("content"):item.text());
            if(NUMBER.matcher(value).matches()) return units(value);
            Matcher match=LENGTH.matcher(value);
            if(match.find()) return units(match.group(1)!=null?match.group(1):match.group(2));
        }
        String value=row instanceof Document?row.select("header,.book-info,.bookinfo,.book_info,.xinxi,.book_other,#info,.info,.book-detail,.detail,.book-meta").text():row.text();
        Matcher match=LENGTH.matcher(value);
        return match.find()?units(match.group(1)!=null?match.group(1):match.group(2)):"";
    }

    private static int declaredCount(Element row) {
        for(Element t:row.select("meta[property$=chapter_count],meta[name=chapterCount],.chapter-count")) {
            String n=clean(t.hasAttr("content")?t.attr("content"):t.text());
            if(n.matches("[1-9]\\d{0,5}")) return Integer.parseInt(n);
        }
        Matcher m=TOTAL.matcher(row instanceof Document?row.select("#info,.info,.book-info,.bookinfo,.xinxi,.book-meta").text():row.text());
        return m.find()?Integer.parseInt(m.group(1)):0;
    }

    private void book(String url,String title,String author,Element row) {
        String selector=row instanceof Document?rule.getBook().getLatestChapter():rule.getSearch().getLatestChapter();
        String latest=empty(selector)?"":text(row,selector).replaceFirst("^(?:最新章节|最后一章|最近更新)[：: ]+","").strip();
        send("book","sourceId",rule.getId(),"title",title,"author",author,"latest",latest,"capacity",concurrency,
             "source",rule.getName(),"url",url,"total",declaredCount(row),
             "size",size(row,row instanceof Document?null:rule.getSearch().getWordCount()));
    }

    private void find(String term) throws Exception {
        Rule.Search r=rule.getSearch();
        boolean post="post".equalsIgnoreCase(r.getMethod());
        String query=post?r.getUrl():r.getUrl().formatted(URLEncoder.encode(term, UTF_8));
        Document doc=fetch(same(query),post?CrawlUtils.buildData(r.getData(),term):null);
        Elements rows=HtmlExtractor.select(doc,r.getResult());
        if(rows.isEmpty()) {
            String name=text(doc,rule.getBook().getBookName());
            if(!name.isEmpty()) book(same(doc.location()).toString(),name,text(doc,rule.getBook().getAuthor()),doc);
            return;
        }
        Set<URI> seen=new HashSet<>();
        for(Element el:rows) {
            String name=text(el,r.getBookName());
            if(name.isEmpty()) continue;
            String raw=HtmlExtractor.extract(el,r.getBookName(), ContentType.ATTR_HREF);
            URI link;
            try {link=same(raw);} catch (Refusal ex) {continue;}
            if(link.equals(origin) || !seen.add(link)) continue;
            book(link.toString(),name,text(el,r.getAuthor()),el);
            if (seen.size()>=30) break;
        }
    }

    private List<Chapter> contents(Document detail) throws Exception {
        Rule.Toc toc=rule.getToc();
        String pattern=rule.getBook().getUrl();
        String id=null;
        if(!empty(pattern)) {
            Matcher m=Pattern.compile(pattern.split("@js:",2)[0]).matcher(detail.location());
            if(m.find() && m.groupCount()>0) id=m.group(1);
        }
        URI first=same(detail.location());
        if(!empty(toc.getUrl())) {
            if(toc.getUrl().contains("%s") && id==null) throw new Refusal("目录链接不完整");
            first=same(toc.getUrl().formatted(id));
        }
        String base=toc.getBaseUri();
        if(base.contains("%s") && id!=null) base=base.formatted(id);
        Set<String> chapterUrls=new HashSet<>();
        List<Chapter> chapters=new ArrayList<>();
        Deque<URI> queue=new ArrayDeque<>();
        Set<URI> known=new LinkedHashSet<>();
        queue.add(first);
        known.add(first);
        while(!queue.isEmpty()) {
            URI page=queue.remove();
            Document doc=page.toString().equals(detail.location())?detail:fetch(page,null);
            if(!empty(base)) doc.setBaseUri(same(base).toString());
            Element list=doc;
            if(!empty(toc.getList())) {
                list=Jsoup.parse(HtmlExtractor.extract(doc,toc.getList(),ContentType.HTML),doc.baseUri());
            }
            Elements items=HtmlExtractor.select(list,toc.getItem());
            if(items.isEmpty()) throw new Refusal("未找到完整的章节目录");
            if(toc.isDesc()) Collections.reverse(items);
            for(Element el:items) {
                String title=clean(el.text());
                String raw=el.absUrl("href");
                if(title.isEmpty() || empty(raw)) throw new Refusal("章节目录不完整");
                String url=same(raw).toString();
                if(!chapterUrls.add(url)) continue;
                if(chapters.size()>=MAX_CHAPTERS) throw new Refusal("章节数超过单本上限");
                chapters.add(Chapter.builder().title(title).url(url).order(chapters.size()+1).build());
            }
            if(empty(toc.getNextPage())) continue;
            for(Element el:HtmlExtractor.select(doc,toc.getNextPage())) {
                String attr=el.hasAttr("value")?"value":"href";
                if(empty(el.attr(attr)) || el.attr(attr).startsWith("#")) continue;
                URI next=same(el.absUrl(attr));
                if(known.add(next)) queue.add(next);
                if(known.size()>500) throw new Refusal("目录分页过多");
            }
        }
        if(chapters.isEmpty()) throw new Refusal("未找到可读章节");
        return chapters;
    }

    private String body(Chapter entry,Set<String> chapterUrls) throws Exception {
        Rule.Chapter spec=rule.getChapter();
        StringBuilder html=new StringBuilder();
        Set<URI> visited=new HashSet<>();
        URI address=same(entry.getUrl());
        while(true) {
            if(!visited.add(address) || visited.size()>80) throw new Refusal("正文分页异常");
            Document page=fetch(address,null);
            String content=HtmlExtractor.extract(page,spec.getContent(),ContentType.HTML);
            if(empty(content)) throw new Refusal("该章没有正文");
            html.append(content);
            if(html.length()>2_000_000) throw new Refusal("章节长度异常");
            if(empty(spec.getNextPage())) break;
            String next;
            String label="";
            if(!empty(spec.getNextPageInJs())) {
                next=HtmlExtractor.extract(page,spec.getNextPageInJs(),ContentType.HTML);
            } else {
                Elements links=HtmlExtractor.select(page,spec.getNextPage());
                if(links.isEmpty()) break;
                next=links.first().absUrl("href");
                label=links.first().text();
            }
            if (!empty(spec.getNextChapterLink()) && next!=null && next.matches(spec.getNextChapterLink())) break;
            if(empty(next)) {
                if(label.contains("下一页")) throw new Refusal("章节分页不完整");
                break;
            }
            URI candidate=same(next);
            if(chapterUrls.contains(candidate.toString()) && !candidate.toString().equals(entry.getUrl())) break;
            if(!next.matches(".*[-_]\\d+\\.html") && label.matches(".*(下一章|没有了|>>|书末页).*")) break;
            address=candidate;
        }
        Chapter copy=Chapter.builder().title(entry.getTitle()).url(entry.getUrl())
            .order(entry.getOrder()).content(html.toString()).build();
        // ChapterFilter updates its config object with the rule on each use.
        // Keep that mutation private while page requests run in parallel.
        Chapter rendered;
        ChapterRenderer renderer=renderers.take();
        try {rendered=renderer.process(copy);}
        finally {renderers.add(renderer);}
        String formatted=rendered.getContent();
        String prefix=rendered.getTitle()+"\n\n";
        if(formatted.startsWith(prefix)) formatted=formatted.substring(prefix.length());
        StringBuilder out=new StringBuilder();
        for(String p:formatted.split("\\R")) {
            if(p.isBlank()) continue;
            String line=p.indexOf('<')<0 && p.indexOf('&')<0
                ?org.jsoup.internal.StringUtil.normaliseWhitespace(p).strip()
                :Jsoup.parseBodyFragment(p).text().strip();
            if(!line.isEmpty()) out.append("　　").append(line).append('\n');
        }
        if(out.isEmpty() || out.toString().strip().matches("(?s).{0,90}(付费|订阅|登录|验证码|访问受限|正在验证|该章已屏蔽|无权访问|暂无内容).{0,120}"))
            throw new Refusal("内容不可用或需要授权");
        return out.toString().stripTrailing();
    }

    // Only catalogue data crosses processes. Never persist a trial chapter.
    private record Directory(String url,long created,String title,String author,String intro,String size,
            List<Chapter> chapters,Set<String> urls) {
        boolean fresh(String book) {
            long now=System.currentTimeMillis();
            return url.equals(book) && created<=now && now-created<FILE_TTL;
        }
    }
    private static byte[] sha(byte[] data) throws Exception {
        return MessageDigest.getInstance("SHA-256").digest(data);
    }
    private Directory restore(Path file,String expected) {
        try {
            if(!Files.isRegularFile(file,LinkOption.NOFOLLOW_LINKS) || Files.size(file)>MAX_DIRECTORY+32) return null;
            byte[] data=Files.readAllBytes(file);
            int len=data.length-32;
            if(len<10) return null;
            var digest=MessageDigest.getInstance("SHA-256");
            digest.update(data,0,len);
            if(!Arrays.equals(digest.digest(),Arrays.copyOfRange(data,len,data.length))) return null;
            try(var in=new DataInputStream(new ByteArrayInputStream(data,0,len))) {
                if(!in.readUTF().equals("ChameleonTOC1") || in.readInt()!=rule.getId() ||
                    !in.readUTF().equals(expected)) return null;
                long created=in.readLong();
                String title=in.readUTF(), author=in.readUTF(), intro=in.readUTF(), size=in.readUTF();
                int count=in.readInt();
                if(count<1 || count>MAX_CHAPTERS || title.isBlank()) return null;
                List<Chapter> list=new ArrayList<>(count);
                Set<String> urls=new HashSet<>();
                for(int i=0;i<count;i++) {
                    String name=in.readUTF(), url=same(in.readUTF()).toString();
                    if(name.isBlank() || !urls.add(url)) return null;
                    list.add(Chapter.builder().title(name).url(url).order(i+1).build());
                }
                Directory info=new Directory(expected,created,title,author,intro,size,list,urls);
                return in.available()==0 && info.fresh(expected)?info:null;
            }
        } catch(Exception invalid) {return null;}
    }

    private void store(Path dest,Directory book) throws Exception {
        var buffer=new ByteArrayOutputStream();
        try(var out=new DataOutputStream(buffer)) {
            out.writeUTF("ChameleonTOC1");
            out.writeInt(rule.getId());
            out.writeUTF(book.url);
            out.writeLong(book.created);
            out.writeUTF(book.title);
            out.writeUTF(book.author);
            out.writeUTF(book.intro);
            out.writeUTF(book.size);
            out.writeInt(book.chapters.size());
            for(Chapter chapter:book.chapters) {
                out.writeUTF(chapter.getTitle());
                out.writeUTF(chapter.getUrl());
                if(buffer.size()>MAX_DIRECTORY) return;
            }
            out.write(sha(buffer.toByteArray()));
        }
        Path partial=Files.createTempFile(CACHE,"toc-", ".writing");
        try {
            try(OutputStream out=Files.newOutputStream(partial)){buffer.writeTo(out);}
            Files.move(partial,dest,StandardCopyOption.REPLACE_EXISTING,StandardCopyOption.ATOMIC_MOVE);
        } finally {Files.deleteIfExists(partial);}
    }

    private Directory directory(URI url) throws Exception {
        String key=url.toString();
        String name=HexFormat.of().formatHex(sha((rule.getId()+"\n"+key).getBytes(UTF_8)));
        Path file=CACHE.resolve(name+".toc");
        int stripe=Integer.parseInt(name.substring(0,2),16);
        // The short-lived metadata worker and main reader may request the same
        // title at once. Only one fetches it, the other consumes the complete TOC.
        synchronized(cacheLocks[stripe%cacheLocks.length]) {
            try (FileChannel shared=FileChannel.open(CACHE.resolve("locks"),StandardOpenOption.CREATE,StandardOpenOption.WRITE)) {
                while(trySlot(shared,stripe,1)==null) Thread.sleep(10);
                Directory cached=restore(file,key);
                if(cached!=null) return cached;
                Document detail=fetch(url,null);
                Rule.Book tags=rule.getBook();
                String title=text(detail,tags.getBookName());
                if(empty(title)) title=detail.select("h1").text().strip();
                if(empty(title)) throw new Refusal("书名无法识别");
                String author=text(detail,tags.getAuthor()).replaceFirst("^作者[：:]\\s*","");
                String intro=text(detail,tags.getIntro());
                if(intro.length()>1024) intro=intro.substring(0,1024);
                String length=size(detail,null);
                List<Chapter> chapters=contents(detail);
                Set<String> links=new HashSet<>();
                for(Chapter ch:chapters) links.add(ch.getUrl());
                Directory book=new Directory(key,System.currentTimeMillis(),title,author,intro,length,chapters,links);
                try {store(file,book);} catch(IOException ignored) { /* Cache is optional. */ }
                return book;
            }
        }
    }

    private static final class Pages {
        final Bridge owner;
        final Directory directory;
        // Three most recent chapters plus a single look-ahead. A new book
        // discards the entire buffer, even when both belong to one source.
        private final LinkedHashMap<Integer,CompletableFuture<String>> recent =
            new LinkedHashMap<>(4,.75f,true);

        Pages(Bridge src,Directory book) {owner=src;directory=book;}

        synchronized CompletableFuture<String> cached(int index) {
            var page=recent.get(index);
            if(page!=null && page.isCompletedExceptionally()) {
                recent.remove(index);
                return null;
            }
            return page;
        }
        synchronized void keep(int index,CompletableFuture<String> page) {
            recent.put(index,page);
            while(recent.size()>4) recent.pollFirstEntry();
        }
    }

    private static Pages active;
    private String content(Pages pages,int index, boolean preview) throws Exception {
        CompletableFuture<String> cache=pages.cached(index);
        if(cache!=null) return cache.get();
        Directory d=pages.directory;
        String text=body(d.chapters.get(index),d.urls);
        if(preview) pages.keep(index,CompletableFuture.completedFuture(text));
        return text;
    }
    private void prefetch(Pages pages,int index) {
        if(index>=pages.directory.chapters.size() || pages.cached(index)!=null) return;
        pages.keep(index,CompletableFuture.supplyAsync(()->{
            Directory d=pages.directory;
            try {return body(d.chapters.get(index),d.urls);}
            catch(Exception ex){throw new CompletionException(ex);}
        },AHEAD));
    }

    private void read(URI url,boolean download,int selected) throws Exception {
        if(active==null || active.owner!=this || !active.directory.fresh(url.toString()))
            active=new Pages(this,directory(url));
        Directory info=active.directory;
        int count=info.chapters.size();
        if(!download) {
            if(selected<0 || selected>=count) throw new Refusal("章节超出目录范围");
            Chapter current=info.chapters.get(selected);
            String content=content(active,selected,true);
            send("preview","title",info.title,"author",info.author,"intro",info.intro,
                 "latest",info.chapters.getLast().getTitle(),"total",count,"size",info.size,"chapter",selected,"heading",current.getTitle(),"text",content);
            prefetch(active,selected+1);
            return;
        }
        download(active);
    }

    private record Chunk(int index,byte[] bytes, boolean missing, boolean halted) {}

    private static Chunk absent(Directory book,int i,boolean halt){
        String title=book.chapters.get(i).getTitle();
        // Leave the original heading in place. Rust records the UTF-8 insertion
        // point, so adding a replacement never shifts any later chapter.
        return new Chunk(i,(title+"\n\n\n\n").getBytes(UTF_8),true,halt);
    }

    private Chunk chapterBlock(Pages pages,int index) throws InterruptedException {
        try {
            Chapter chapter=pages.directory.chapters.get(index);
            String block=chapter.getTitle()+"\n\n"+content(pages,index,false)+"\n\n";
            return new Chunk(index,block.getBytes(UTF_8),false,false);
        } catch(InterruptedException e) {
            throw e;
        } catch(Exception e) {
            Throwable cause=e instanceof ExecutionException ? e.getCause() : e;
            String why=String.valueOf(cause.getMessage());
            boolean denied=cause instanceof Refusal &&
                (why.contains("限制请求")||why.contains("未允许本次访问")||why.contains("需要登录或验证"));
            return absent(pages.directory,index,denied);
        }
    }

    private void progress(int received,int written,int failed,int total,int workers,long bytes,
                          long start,int base) {
        long ms=TimeUnit.NANOSECONDS.toMillis(System.nanoTime()-start);
        double rate=ms>0?Math.round(10000.0*(received-failed)/ms)/10.0:0.0;
        send("progress","done",received,"written",written,"failed",failed,"total",total,
            "workers",workers,"bytes",bytes,"requests",requests.get()-base,
            "elapsedMs",ms,"chaptersPerSec",rate);
    }

    private void download(Pages pages) throws Exception {
        int total=pages.directory.chapters.size(), workers=Math.min(total,concurrency);
        Path partial=Path.of("book.part"),result=Path.of("book.txt");
        Path missing=Path.of("missing.json"),draft=Path.of("missing.part");
        if(Files.exists(result)||Files.exists(partial)||Files.exists(missing)||Files.exists(draft))
            throw new Refusal("请使用新的临时目录");
        int base=requests.get();
        long start=System.nanoTime();
        progress(0,0,0,total,workers,0,start,base);
        long size=0;
        int failed=0;
        boolean committed=false;
        try {
            try(ExecutorService pool=Executors.newVirtualThreadPerTaskExecutor();
                OutputStream writer=new BufferedOutputStream(Files.newOutputStream(partial,StandardOpenOption.CREATE_NEW));
                BufferedWriter gaps=Files.newBufferedWriter(draft,UTF_8,StandardOpenOption.CREATE_NEW)) {
                var completed=new ExecutorCompletionService<Chunk>(pool);
                Map<Integer,Chunk> waiting=new HashMap<>();
                long buffered=0;
                int next=0,inFlight=0,written=0,received=0,recorded=0;
                boolean halted=false;
                gaps.write('[');
                try {
                    while(received<total) {
                        // Continue filling idle workers when an early response is
                        // late. Bound the reorder queue by bytes, not chapter count.
                        while(!halted && inFlight<workers && next<total && buffered<16L*1024*1024) {
                            int n=next++;
                            completed.submit(()->chapterBlock(pages,n));
                            inFlight++;
                        }
                        Chunk ready;
                        if(inFlight>0) {
                            ready=completed.take().get();
                            inFlight--;
                        } else if(halted) {
                            ready=absent(pages.directory,next++,true);
                        } else {
                            throw new Refusal("章节顺序异常，下载已停止");
                        }
                        halted |= ready.halted;
                        received++;
                        if(ready.missing) failed++;
                        buffered+=ready.bytes.length;
                        if(size+buffered>128L*1024*1024) throw new Refusal("书籍超过 128 MiB");
                        waiting.put(ready.index,ready);
                        for(Chunk block;(block=waiting.remove(written))!=null;written++) {
                            if(block.missing) {
                                if(recorded++!=0) gaps.write(',');
                                JSONObject gap=JSONUtil.createObj();
                                gap.set("index",written);
                                gap.set("heading",pages.directory.chapters.get(written).getTitle());
                                gap.set("offset",size+block.bytes.length-2);
                                gaps.write(gap.toString());
                            }
                            writer.write(block.bytes);
                            size+=block.bytes.length;
                            buffered-=block.bytes.length;
                        }
                        if(received<total && (!halted || inFlight>0))
                            progress(received,written,failed,total,workers,size+buffered,start,base);
                    }
                    if(written!=total||recorded!=failed)
                        throw new Refusal("章节校验失败，请重试");
                    if(failed==total) throw new Refusal(halted?"书源暂时限制请求，请稍后再试":"未能读取任何章节，请更换版本");
                    gaps.write(']');
                } finally {pool.shutdownNow();}
            }
            if(failed>0) Files.move(draft,missing,StandardCopyOption.ATOMIC_MOVE);
            Files.move(partial,result,StandardCopyOption.ATOMIC_MOVE);
            committed=true;
            progress(total,total,failed,total,workers,size,start,base);
        } finally {
            Files.deleteIfExists(partial);
            Files.deleteIfExists(draft);
            if(!committed) Files.deleteIfExists(missing);
        }
    }
}
