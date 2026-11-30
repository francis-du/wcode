// Full production DOM regression, offline; generate with browser.cjs first.
import AppKit
import Foundation
import WebKit

final class BrowserAudit: NSObject, WKNavigationDelegate {
    let web: WKWebView
    let widths = [320,375,720,900,1024,1240,1280,1440,1461,1597,1676,1920]
    var scenarios: [(Int,String,String,String)] = []
    var reports: [[String:Any]] = []
    var index = 0
    var totalCases = 0
    var finished = false
    var phase = "initializing"
    var screenshotPrefix: String?
    // The 256-case matrix needs bounded headroom on shared CI runners.
    var timeoutSeconds: Double = 180
    let check = #"""
    (()=>{
      const errors=[], diagnostics=[], r=e=>e.getBoundingClientRect(), visible=e=>e.getClientRects().length>0;
      const describe=el=>{
        if(!el)return null;
        const b=r(el),s=getComputedStyle(el);
        const className=typeof el.className==='object'&&el.className?.baseVal!==undefined?el.className.baseVal:String(el.className||'');
        return {tag:el.tagName,id:el.id,className,left:b.left,right:b.right,top:b.top,bottom:b.bottom,width:b.width,height:b.height,scrollWidth:el.scrollWidth,clientWidth:el.clientWidth,scrollHeight:el.scrollHeight,clientHeight:el.clientHeight,display:s.display,position:s.position,minWidth:s.minWidth,maxWidth:s.maxWidth,gridTemplateColumns:s.gridTemplateColumns,gridTemplateRows:s.gridTemplateRows,margin:s.margin,padding:s.padding,overflow:s.overflow,transform:s.transform};
      };
      const check=(ok,label,el=null,parent=null)=>{
        if(ok)return;
        errors.push(label);
        diagnostics.push({label,element:describe(el),parent:describe(parent)});
      };
      check(window.__layoutReady===true,'production boot failed');
      check(document.fonts.status==='loaded','font geometry not ready');
      const expected=window.__auditExpected;
      check(Boolean(expected),'missing requested scenario');
      if(expected){
        check(innerWidth===expected.width,'requested viewport not observed');
        check(state.language===expected.language&&state.theme===expected.theme,'requested language/theme not observed');
        const graph=expected.view.startsWith('codegraph'),architecture=expected.view.startsWith('architecture-');
        check(state.workspaceTab===(graph||architecture?'architecture':expected.view),'requested tab not observed');
        if(graph||architecture){
          const view=graph?'codegraph':expected.view==='architecture-components'?'components':expected.view==='architecture-dependencies'?'graph':'blueprint';
          check(state.architectureView===view,'requested architecture view not observed');
        }
        if(graph){
          check(state.codeGraphView===(expected.view==='codegraph'?'overview':'focus'),'requested graph view not observed');
          check((state.codeGraphFull===true)===(expected.view==='codegraph-full'),'requested fullscreen state not observed');
          if(expected.view==='codegraph-source')check(state.codeGraphInspectorOpen===true,'requested source inspector not observed');
        }
      }
      check(document.documentElement.scrollWidth<=innerWidth+1,'page overflow',document.documentElement);
      if(document.documentElement.scrollWidth>innerWidth+1){
        const overflowers=[...document.querySelectorAll('body *')].filter(el=>{if(!visible(el))return false;const b=r(el);return b.right>innerWidth+1||b.left<-1;}).slice(0,20).map(describe);
        diagnostics.push({label:'page overflow offenders',overflowers});
        if(state.workspaceTab==='architecture'&&state.architectureView==='codegraph'){
          diagnostics.push({label:'code graph containment',section:describe(document.getElementById('codeGraphSection')),layout:describe(document.querySelector('.code-graph-layout')),canvas:describe(document.querySelector('.code-graph-canvas')),map:describe(document.getElementById('codeGraphMap')),viewport:describe(document.querySelector('.code-graph-viewport')),svg:describe(document.querySelector('.code-graph-diagram')),inspector:describe(document.getElementById('codeGraphInspector')),why:describe(document.querySelector('.code-graph-why')),whyRows:[...document.querySelectorAll('.code-graph-why>div')].slice(0,4).map(describe)});
        }
      }
      check(document.querySelectorAll('[role="tab"][aria-selected="true"]').length===1,'tab selection');
      const activePanel=document.querySelector(`[data-workspace-panel="${state.workspaceTab}"]`);
      check(activePanel&&visible(activePanel),'active workspace panel hidden',activePanel);
      for(const selector of ['.bar-row','.frontier-row','.evidence-ledger-head','.evidence-ledger-row','.evidence-inspector-identity','.proof-signal-card','.workspace-context','.global-bar','.evidence-inspector-card','.evidence-inspector-section','.evidence-inspector-card .inspector-chip-list','.evidence-inspector-section pre','.observation-coverage-grid','.observation-surface','.code-graph-source-paging','.execution-worker','.execution-worker-facts','.execution-worker-result','.execution-worker-head']){
        document.querySelectorAll(selector).forEach((el,i)=>{
          if(!visible(el))return;
          check(el.scrollWidth<=el.clientWidth+1,selector+' content overflow '+i,el,el.parentElement);
          if(selector==='.bar-row'){
            const a=r(el.querySelector('.bar-name')),b=r(el.querySelector('.bar-val')),c=r(el.querySelector('.bar-track'));
            check(a.right<=b.left+1,'stat overlap',el);check(c.top>=Math.max(a.bottom,b.bottom)-1,'bar overlap',el);
          }
        });
      }
      document.querySelectorAll('.adaptive-cards,.code-distribution,.proof-main-grid,.proof-signal-grid').forEach(grid=>{
        if(!visible(grid))return;const parent=r(grid),children=[...grid.children].filter(visible);
        children.forEach((child,i)=>{const a=r(child);check(a.left>=parent.left-1&&a.right<=parent.right+1&&a.bottom<=parent.bottom+1,'grid child outside '+grid.className,child,grid);
          children.slice(i+1).forEach(other=>{const b=r(other);check(Math.min(a.right,b.right)-Math.max(a.left,b.left)<=1||Math.min(a.bottom,b.bottom)-Math.max(a.top,b.top)<=1,'grid overlap '+grid.className,child,other);});});
      });
      if(state.workspaceTab==='overview'){
        document.querySelectorAll('.object-navigator-item').forEach(row=>{
          if(!visible(row))return;
          const kind=row.querySelector('.object-navigator-kind'),title=row.querySelector('.object-navigator-copy');
          if(!kind||!title)return;
          const label=document.createRange();
          label.selectNodeContents(kind);
          check(label.getBoundingClientRect().right<=r(title).left+1,'object type text overlaps its title',kind,row);
        });
      }
      if(state.workspaceTab==='changes'){
        const inspector=document.querySelector('.change-inspector'),source=inspector?.querySelector('.change-source');
        check(inspector&&visible(inspector),'change inspector hidden',inspector);
        check(source&&source.querySelectorAll('.change-source-line').length>3,'real source rows missing',source);
        if(source){
          check(source.getAttribute('tabindex')==='0'&&source.getAttribute('role')==='region','source not keyboard scrollable',source);
          const a=r(source),b=r(inspector);
          check(a.left>=b.left-1&&a.right<=b.right+1,'source scroll viewport escapes inspector',source,inspector);
          check(!source.querySelector('script'),'source markup executed',source);
        }
        check(inspector?.querySelectorAll('[data-change-layer]').length===3,'comparison layers missing',inspector);
      }
      check(document.querySelectorAll('.observation-surface').length===9,'observation drilldowns missing',document.getElementById('observationCoverage'));
      if(state.workspaceTab==='files'){
        for(const area of ['fileTree','largeFiles']){
          const buttons=[...document.getElementById(area).querySelectorAll('[data-source-path]')];
          check(buttons.length>0,'source navigation absent '+area,document.getElementById(area));
          buttons.forEach(button=>check(button.tagName==='BUTTON'&&button.type==='button'&&Boolean(button.getAttribute('aria-label')),'source row not keyboard accessible',button));
        }
      }
      if(state.workspaceTab==='requirements'){
        setRequirementFilter('changed');
        const pressed=[...document.querySelectorAll('.filter')].filter(b=>b.getAttribute('aria-pressed')==='true').map(b=>b.dataset.filter);
        check(pressed.length===1&&pressed[0]==='changed','requirement filter buttons follow the state');
        setRequirementFilter('all');
        const restored=[...document.querySelectorAll('.filter')].filter(b=>b.getAttribute('aria-pressed')==='true').map(b=>b.dataset.filter);
        check(restored.length===1&&restored[0]==='all','requirement filter buttons follow a programmatic reset');
        document.querySelector('.filter[data-filter="changed"]').click();
        check(state.filter==='changed','requirement filter click updates the state');
        const clicked=[...document.querySelectorAll('.filter')].filter(b=>b.getAttribute('aria-pressed')==='true').map(b=>b.dataset.filter);
        check(clicked.length===1&&clicked[0]==='changed','requirement filter click moves the active button');
        setRequirementFilter('all');
      }
      if(state.workspaceTab==='architecture'&&state.architectureView==='codegraph'&&state.codeGraphInspectorOpen){
        const source=document.querySelector('.code-graph-source'),paging=source?.querySelector('.code-graph-source-paging');
        check(source&&visible(source),'source preview hidden',source);
        check(paging?.querySelectorAll('[data-code-source-page]').length===2,'source paging controls missing',paging);
        check((paging?.textContent||'').includes('241–243 / 808'),'source paging bounds missing',paging);
        check(!source?.querySelector('script'),'source preview markup executed',source);
      }
      if(state.workspaceTab==='overview'||state.workspaceTab==='activity'){
        const ownership=document.querySelector('.execution-workers');
        check(ownership&&(state.workspaceTab!=='activity'||visible(ownership)),'model ownership hidden',ownership);
        check(ownership?.querySelectorAll('.execution-worker').length===2,'claimed task/report rows missing',ownership);
        check(!ownership?.querySelector('script'),'worker report markup executed',ownership);
        check(!(ownership?.innerHTML||'').includes('CLAIM_PRIVATE_SECRET'),'private claim token exposed',ownership);
        check(ownership?.querySelector('.execution-worker-result .pill')?.classList.contains('warn'),'worker completion certified as verification',ownership);
      }
      if(state.workspaceTab==='activity'){
        const savedWorklist=state.project.execution.worklist,savedView={...worklistViewScope()},savedRevision=state.project.execution.revision,savedSync=state.syncError;
        state.project.execution.worklist={available:true,exists:true,revision:9001,items_included:true,truncated:false,counts:{done:12,pending:1,blocked:1},runnable:['next'],items:[
          ...Array.from({length:12},(_,i)=>({id:'history-'+i,title:'Historical '+i,status:'done'})),
          {id:'next',title:'工程任务',status:'pending',depends_on:['history-11'],note:'Inspect the observed dependency before continuing.'},
          {id:'blocked',title:'Needs attention',status:'blocked',note:'<script>not executable</script>'}
        ]};
        setWorklistView('open','',0);
        check(document.querySelectorAll('[data-worklist-task]').length===2,'queue prioritizes open work');
        check(document.querySelector('[data-worklist-task="next"]'),'pending task hidden by history');
        check(!document.querySelector('.execution-workers script'),'queue note executes markup');
        for(const selector of ['.worklist-toolbar','.worklist-pagination','.worklist-task-state','.worklist-dependencies','.worklist-task-note']){
          document.querySelectorAll(selector).forEach(el=>check(el.scrollWidth<=el.clientWidth+1,selector+' native overflow',el));
        }
        let filter=document.querySelector('[data-worklist-filter]');filter.value='done';filter.dispatchEvent(new Event('change',{bubbles:true}));
        check(document.querySelectorAll('[data-worklist-task]').length===8,'completed task page bounded');
        document.querySelector('[data-worklist-next]').click();
        check(document.querySelectorAll('[data-worklist-task]').length===4,'remaining completed tasks reachable');
        filter=document.querySelector('[data-worklist-filter]');filter.value='open';filter.dispatchEvent(new Event('change',{bubbles:true}));
        let search=document.querySelector('[data-worklist-search]');search.focus();search.value='工';search.dispatchEvent(new Event('input',{bubbles:true}));
        search=document.querySelector('[data-worklist-search]');search.setSelectionRange(1,1);
        state.project.execution.revision++;renderExecutionStatus();
        check(document.activeElement===document.querySelector('[data-worklist-search]'),'background render preserves search focus');
        check(document.activeElement.selectionStart===1,'background render preserves search caret');
        search=document.querySelector('[data-worklist-search]');search.value='';search.dispatchEvent(new Event('input',{bubbles:true}));
        search=document.querySelector('[data-worklist-search]');search.focus();
        search.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true,data:'工'}));search.value='工程';
        search.dispatchEvent(new InputEvent('input',{bubbles:true,isComposing:true,data:'程'}));
        state.project.execution.revision++;renderExecutionStatus();
        check(document.querySelector('[data-worklist-search]')===search&&search.value==='工程','background render preserves Chinese composition');
        state.project.execution.worklist.revision++;state.project.execution.worklist.runnable=[];
        state.project.execution.worklist.items.find(item=>item.id==='next').status='blocked';renderExecutionStatus();
        check(!document.querySelector('[data-worklist-runnable]'),'fresh revision withdraws runnable while composing');
        check(document.querySelector('[data-worklist-search]')===search,'fresh revision preserves composing input');
        state.syncError=true;renderExecutionStatus();
        check(!document.querySelector('[data-worklist-runnable]'),'failure withdraws runnable while composing');
        check(document.querySelector('[data-worklist-search]')===search,'freshness update preserves composing input');
        search.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:'工程'}));
        check(worklistViewScope().query==='工程'&&document.querySelectorAll('[data-worklist-task]').length===1,'composition applies committed search');
        state.project.execution.worklist=savedWorklist;state.project.execution.revision=savedRevision;state.syncError=savedSync;state.worklistViewScope=savedView;renderExecutionStatus();
      }
      if(state.workspaceTab==='activity'){
        clearRuntimeJobs();
        const retained=(digit,status,origin)=>({task_id:'TASK-'+digit.repeat(20)+'-'+'a'.repeat(32),workspace:state.current,tool:'run_command',status,origin,can_cancel:false,created_at_ms:1,updated_at_ms:2,completion_is_not_success:true});
        state.runtimeJobs=[retained('1','working','mcp'),retained('2','failed','ui')];state.runtimeJobsLoaded=true;state.runtimeJobsTruncated=true;renderRuntimeJobs();
        const stateSelect=document.querySelector('[data-jobs-state]');
        check(stateSelect?.tagName==='SELECT','native task-state filter');
        stateSelect.value='failed';stateSelect.dispatchEvent(new Event('change',{bubbles:true}));
        const originSelect=document.querySelector('[data-jobs-origin]');originSelect.value='ui';originSelect.dispatchEvent(new Event('change',{bubbles:true}));
        check(document.querySelectorAll('#runtimeJobList [data-job-id]').length===1,'task filters compose over retained rows');
        check(document.activeElement===document.querySelector('[data-jobs-origin]'),'filter rerender restores focus');
        check((document.getElementById('runtimeJobList').textContent||'').includes(state.language==='zh-CN'?'2 条保留记录中的 1 条':'1 of 2'),'filtered retained denominator');
        check((document.getElementById('runtimeJobMessage').textContent||'').includes(state.language==='zh-CN'?'截断':'truncated'),'filtered partial coverage remains explicit');
        check(!document.querySelector('#runtimeJobDetail [data-job-cancel]'),'filter creates no cancellation authority');
        {
        const fragment=(text,truncated=false,redacted=false)=>({text,total_bytes:new TextEncoder().encode(text).length,truncated,redacted});
        state.runtimeJobSelected=state.runtimeJobs[0].task_id;
        state.runtimeJob={schema_version:1,kind:'command_job',task_id:state.runtimeJobSelected,workspace:state.current,tool:'run_command',
          status:'completed',origin:'mcp',can_cancel:false,success:false,exit_code:1,error:null,completion_is_not_success:true,acceptance_ready:false,
          stdout:fragment(Array.from({length:55},(_,i)=>(i===0?'<script>needle</script>':'needle line '+i)).join('\n'),true),
          stderr:fragment('needle stderr\nneedle [REDACTED]',false,true)};
        renderRuntimeJobs();
        let outputQuery=document.querySelector('[data-job-output-query]');outputQuery.focus();outputQuery.value='needle';outputQuery.dispatchEvent(new Event('input',{bubbles:true}));
        check(document.querySelectorAll('[data-job-output-match]').length===25,'output search page bounded');
        check(runtimeJobOutputView().total_matches===57,'output search counts matching retained lines');
        check(!document.querySelector('#runtimeJobOutput script'),'output search escapes markup');
        document.querySelector('[data-job-output-page="1"]').focus();document.querySelector('[data-job-output-page="1"]').click();
        check(runtimeJobOutputView().page===1&&document.querySelectorAll('[data-job-output-match]').length===25,'second output page reachable');
        check(document.activeElement===document.querySelector('[data-job-output-page="2"]'),'keyboard output pagination keeps focus on next page');
        document.querySelector('[data-job-output-page="2"]').focus();document.querySelector('[data-job-output-page="2"]').click();
        check(document.querySelectorAll('[data-job-output-match]').length===7,'last output page reachable');
        check(document.activeElement===document.querySelector('[data-job-output-page="1"]'),'last output page restores focus to enabled previous page');
        let outputStream=document.querySelector('[data-job-output-stream]');outputStream.value='stderr';outputStream.dispatchEvent(new Event('change',{bubbles:true}));
        check(runtimeJobOutputView().page===0&&runtimeJobOutputView().total_matches===2,'stream selection resets page without mixing lines');
        outputQuery=document.querySelector('[data-job-output-query]');outputQuery.value='absent';outputQuery.dispatchEvent(new Event('input',{bubbles:true}));
        check(document.querySelector('[data-job-output-empty]'),'zero retained matches explicit');
        check((document.querySelector('[data-job-output-coverage]').textContent||'').includes(state.language==='zh-CN'?'脱敏':'redacted'),'zero matches retain redaction scope');
        outputStream=document.querySelector('[data-job-output-stream]');outputStream.value='all';outputStream.dispatchEvent(new Event('change',{bubbles:true}));
        outputQuery=document.querySelector('[data-job-output-query]');outputQuery.focus();outputQuery.value='needle';outputQuery.dispatchEvent(new Event('input',{bubbles:true}));
        outputQuery=document.querySelector('[data-job-output-query]');outputQuery.setSelectionRange(3,3);
        document.querySelector('[data-job-output-raw="stdout"]').open=false;
        state.runtimeJob={...state.runtimeJob,stdout:fragment(state.runtimeJob.stdout.text+'\nneedle fresh',true)};renderRuntimeJobs();
        check(document.activeElement===document.querySelector('[data-job-output-query]')&&document.activeElement.selectionStart===3,'job refresh preserves output search focus and caret');
        check(!document.querySelector('[data-job-output-raw="stdout"]').open,'job refresh preserves collapsed raw stream');
        outputQuery=document.querySelector('[data-job-output-query]');
        outputQuery.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true,data:'定'}));outputQuery.value='定位';
        outputQuery.dispatchEvent(new InputEvent('input',{bubbles:true,isComposing:true,data:'位'}));
        state.runtimeJob={...state.runtimeJob,stdout:fragment(state.runtimeJob.stdout.text+'\n定位',true)};renderRuntimeJobs();
        check(document.querySelector('[data-job-output-query]')===outputQuery&&outputQuery.value==='定位','output refresh preserves Chinese composition');
        outputQuery.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:'定位'}));
        check(runtimeJobOutputView().query==='定位'&&runtimeJobOutputView().total_matches===1,'output composition commits literal search');
        for(const selector of ['#runtimeJobOutputFilters','#runtimeJobOutput','#runtimeJobOutput [data-job-output-stream-name]']){
          const elements=[...document.querySelectorAll(selector)];
          check(elements.length>0,selector+' output geometry targets exist');
          elements.forEach(el=>check(el.scrollWidth<=el.clientWidth+1,selector+' native overflow',el));
        }
        const obsoleteOutput=document.querySelector('[data-job-output-query]');
        state.runtimeJobSelected=state.runtimeJobs[1].task_id;state.runtimeJob={...state.runtimeJob,task_id:state.runtimeJobSelected};renderRuntimeJobs();
        obsoleteOutput.value='old-query';obsoleteOutput.dispatchEvent(new Event('input',{bubbles:true}));
        check(runtimeJobOutputScope().query==='','obsolete output controls cannot change another task');
        }
        const selected=state.runtimeJobs[1],stream=(text,extra={})=>({text,total_bytes:new TextEncoder().encode(text).length,truncated:false,redacted:false,...extra});
        const log=Array.from({length:160},(_,i)=>`line ${i}: ${i%50===0?'ERROR [x] 海':'normal output'}`).join('\n')+'\n<script>LOG_MUST_NOT_EXECUTE</script>\n'+'long_unbroken_output_'.repeat(120);
        state.runtimeJobSelected=selected.task_id;
        state.runtimeJob={schema_version:1,kind:'command_job',workspace:state.current,task_id:selected.task_id,tool:'run_command',origin:'ui',status:'failed',can_cancel:false,success:false,exit_code:1,error:null,completion_is_not_success:true,acceptance_ready:false,stdout:stream(log),stderr:stream('[REDACTED]',{truncated:true,redacted:true,total_bytes:90000})};
        renderRuntimeJobs();
        const outputHost=document.getElementById('runtimeJobOutput'),outputFilters=document.getElementById('runtimeJobOutputFilters');
        const outputQuery=()=>document.querySelector('[data-job-output-query]'),outputStream=()=>document.querySelector('[data-job-output-stream]');
        const outputDetails=name=>outputHost.querySelector(`[data-job-output-stream-name="${name}"]`),outputText=name=>outputDetails(name)?.querySelector('[data-job-output-text]');
        check(document.querySelector('#runtimeJobList [aria-pressed="true"]')?.classList.contains('selected'),'selected job has visible and accessible state');
        check(outputQuery()?.type==='search'&&outputStream()?.tagName==='SELECT','native output search and stream filters');
        check(!outputHost.querySelector('script'),'retained job output markup executed');
        const firstLog=outputText('stdout'),consoleNode=document.querySelector('.runtime-job-console');
        check(firstLog&&visible(firstLog),'retained stdout visible',firstLog);
        if(firstLog){
          check(firstLog.getAttribute('tabindex')==='0'&&firstLog.getAttribute('role')==='region','retained output keyboard scrolling',firstLog);
          check(firstLog.clientHeight>0&&firstLog.clientHeight<=381&&firstLog.scrollHeight>firstLog.clientHeight,'bounded scrollable stdout',firstLog);
          const a=r(firstLog),b=r(consoleNode);check(a.left>=b.left-1&&a.right<=b.right+1,'log viewport escapes console',firstLog,consoleNode);
          firstLog.focus({preventScroll:true});firstLog.scrollTop=120;outputDetails('stderr').open=false;
          state.runtimeJobsBusy=true;renderRuntimeJobs();state.runtimeJobsBusy=false;renderRuntimeJobs();
          check(outputText('stdout')===firstLog&&outputText('stdout').scrollTop===120,'unchanged poll preserves log DOM and scroll');
          state.runtimeJob={...state.runtimeJob,stdout:stream(log+'\nnew data')};renderRuntimeJobs();
          check(outputText('stdout').scrollTop===120&&outputDetails('stderr').open===false,'updated log preserves scroll and disclosure');
          check(document.activeElement===outputText('stdout'),'updated log preserves keyboard focus');
        }
        const fetchBefore=window.fetch;let outputRequests=0;
        window.fetch=()=>{outputRequests++;return Promise.resolve({ok:false,status:503,json:async()=>({})});};
        const matchCase=outputFilters.querySelector('[data-job-output-case]');
        check(matchCase?.type==='checkbox'&&matchCase.checked,'output search defaults to case sensitive');
        matchCase.checked=false;matchCase.dispatchEvent(new Event('change',{bubbles:true}));
        const search=outputQuery();search.focus();search.value='error [x]';search.setSelectionRange(4,4);search.dispatchEvent(new Event('input',{bubbles:true}));
        check(outputQuery()===search&&document.activeElement===search&&search.selectionStart===4,'typing retains search focus and caret');
        check((outputHost.textContent||'').includes(state.language==='zh-CN'?'4 行匹配':'4 matching lines'),'literal case-insensitive output search');
        check((outputText('stdout')?.textContent||'').includes('1: line 0: ERROR [x] 海'),'search retains relative line positions');
        state.runtimeJobsBusy=true;renderRuntimeJobs();state.runtimeJobsBusy=false;renderRuntimeJobs();
        check(outputQuery()===search&&document.activeElement===search,'poll preserves focused output search');
        outputStream().value='stdout';outputStream().dispatchEvent(new Event('change',{bubbles:true}));
        check(!outputDetails('stderr'),'stream selection hides other stream');
        check((outputHost.textContent||'').includes(state.language==='zh-CN'?'输出已截断':'Output was truncated'),'hidden stream truncation remains explicit');
        check((outputHost.textContent||'').includes(state.language==='zh-CN'?'已经脱敏':'redacted before display and search'),'hidden stream redaction remains explicit');
        outputFilters.querySelector('[data-job-output-clear]').click();
        check(outputQuery().value===''&&document.activeElement===outputQuery(),'clear output search restores focus');
        outputFilters.querySelector('[data-job-output-end]').click();
        check(outputText('stdout').scrollTop>0,'explicit jump to retained output end');
        const staleSearch=outputQuery();
        state.runtimeJobSelected=state.runtimeJobs[0].task_id;state.runtimeJob={...state.runtimeJob,task_id:state.runtimeJobSelected,origin:'mcp'};renderRuntimeJobs();
        check(outputQuery().value===''&&outputStream().value==='all'&&outputText('stdout').scrollTop===0&&outputDetails('stderr').open,'new job resets output view');
        staleSearch.value='obsolete';staleSearch.dispatchEvent(new Event('input',{bubbles:true}));
        check(outputQuery().value==='','detached output search cannot retarget a new job');
        check(outputRequests===0,'output inspection creates no requests');window.fetch=fetchBefore;
        for(const el of [consoleNode,outputFilters,...outputFilters.querySelectorAll('label'),outputHost,...outputHost.querySelectorAll('details')]){
          if(visible(el))check(el.scrollWidth<=el.clientWidth+1,'output inspector content overflow',el,el.parentElement);
        }
        check(document.documentElement.scrollWidth<=innerWidth+1,'populated jobs cause page overflow',document.documentElement);
        const old=document.querySelector('[data-jobs-origin]');clearRuntimeJobs();renderRuntimeJobs();old.value='mcp';old.dispatchEvent(new Event('change',{bubbles:true}));
        check(state.runtimeJobsOriginFilter==='all','obsolete filter control rejected');
        check(outputHost.textContent===''&&outputFilters.textContent==='','clearing jobs removes retained logs immediately');
      }
      if(state.workspaceTab==='overview'){
        const acceptance=document.getElementById('statusSummary'),table=acceptance?.querySelector('.acceptance-check-table');
        check((acceptance?.textContent||'').includes(state.language==='zh-CN'?'验收阻塞':'Acceptance blocked'),'canonical acceptance failure missing',acceptance);
        check(acceptance?.querySelectorAll('.acceptance-check-table tbody tr').length===3,'required checks missing',acceptance);
        check(!acceptance?.querySelector('script'),'acceptance markup executed',acceptance);
        check(table?.getAttribute('tabindex')==='0'&&table?.getAttribute('role')==='region','required checks are not keyboard scrollable',table);
        if(table){const a=r(table),b=r(acceptance);check(a.left>=b.left-1&&a.right<=b.right+1,'required checks viewport escapes acceptance',table,acceptance);}
        const evidenceLink=acceptance?.querySelector('[data-acceptance-evidence="e0"]');
        evidenceLink?.click();
        check(state.workspaceTab==='proof'&&state.selectedEvidenceKey==='e0','acceptance evidence did not select exact ledger row',evidenceLink);
        activateWorkspaceTab('overview');
        const section=document.getElementById('fitnessSection');
        check(section&&visible(section),'fitness overview hidden',section);
        check(document.querySelectorAll('#fitnessBenchmark tbody tr').length===6,'fitness benchmark matrix missing',section);
        check(document.querySelectorAll('#fitnessObservatory tbody tr').length===1,'fitness runtime outcomes missing',section);
        check((section?.textContent||'').includes('3/6'),'fitness raw denominator missing',section);
        for(const region of section.querySelectorAll('.fitness-table-wrap')){
          const b=r(region),parent=r(region.parentElement);
          check(region.getAttribute('tabindex')==='0'&&region.getAttribute('role')==='region','fitness table not keyboard accessible',region);
          check(b.left>=parent.left-1&&b.right<=parent.right+1,'fitness scroll region escapes panel',region,region.parentElement);
          check(region.clientWidth>0&&region.scrollWidth>=region.clientWidth,'fitness scroll region invalid',region);
        }
        for(const block of section.querySelectorAll('.fitness-summary,.fitness-boundaries')){
          check(block.scrollWidth<=block.clientWidth+1,'fitness metadata overflow',block,block.parentElement);
        }
      }
      if(state.workspaceTab==='proof'){
        check(document.querySelectorAll('[data-evidence-key]').length===32,'missing populated ledger');
        check(!document.querySelector('.evidence-inspector-section .inspector-chip.good'),'failed proof green');
      }
      if(state.workspaceTab==='architecture'&&state.architectureView==='blueprint') check(visible(document.getElementById('architectureBlueprint')),'system map hidden',document.getElementById('architectureBlueprint'));
      if(state.workspaceTab==='architecture'&&state.architectureView==='components') check(visible(document.getElementById('componentCards')),'component cards hidden',document.getElementById('componentCards'));
      if(state.workspaceTab==='architecture'&&state.architectureView==='graph'){
        const ledger=document.getElementById('architectureGraph'),details=ledger.querySelector('.dependency-record .dependency-evidence');
        check(visible(ledger),'dependency graph hidden',ledger);
        check(ledger.querySelectorAll('[data-dependency-component]').length===2,'missing dependency observations',ledger);
        check(details,'missing source evidence details',ledger);
        if(details)details.open=true;
        const candidates=ledger.querySelector('.dependency-candidates');
        check(candidates&&visible(candidates),'unresolved source relations hidden',candidates);
        check((candidates?.textContent||'').includes('140'),'candidate truncation count hidden',candidates);
        check((details?.textContent||'').includes('tree-sitter'),'source provider missing',details);
        check((ledger.textContent||'').includes(state.language==='zh-CN'?'本次快照不完整':'This snapshot is partial'),'partial graph warning missing',ledger);
        for(const block of ledger.querySelectorAll('.dependency-evidence,.dependency-evidence-endpoint')){
          check(block.scrollWidth<=block.clientWidth+1,'dependency evidence overflow',block,block.parentElement);
        }
      }
      if(state.workspaceTab==='architecture'&&state.architectureView==='codegraph'){
        const section=document.getElementById('codeGraphSection'),viewport=section?.querySelector('.code-graph-viewport'),canvas=section?.querySelector('.code-graph-canvas'),inspector=document.getElementById('codeGraphInspector'),full=state.codeGraphFull===true,overview=state.codeGraphView==='overview';
        check(section&&visible(section),'code graph hidden',section);
        if(overview){
          check(document.querySelectorAll('[data-code-overview-node]').length>=6,'missing repository overview nodes',section);
          check((document.getElementById('codeGraphSummary')?.textContent||'').includes(state.language==='zh-CN'?'仓库概览':'Repository overview'),'missing repository overview summary',document.getElementById('codeGraphSummary'));
        }else{
          check(document.querySelectorAll('[data-code-node]').length>=17,'missing dense populated code graph',section);
          check((inspector?.textContent||'').includes('renderProject'),'missing code graph inspector focus',inspector);
        }
        check(viewport&&viewport.scrollWidth>=viewport.clientWidth,'code graph viewport invalid',viewport);
        check(canvas&&canvas.scrollWidth<=canvas.clientWidth+1,'code graph canvas outer overflow',canvas);
        check(section?.querySelector('.code-graph-search')?.value==='','automatic graph seed leaked into search box',section?.querySelector('.code-graph-search'));
        if(full){
          const box=r(section),button=document.getElementById('codeGraphFull');
          check(section.classList.contains('code-graph-fullscreen'),'full-screen class missing',section);
          check(document.documentElement.classList.contains('code-graph-fullscreen-open'),'document full-screen lock missing',document.documentElement);
          check(button?.getAttribute('aria-pressed')==='true','full-screen toggle state missing',button);
          check(Math.abs(box.left)<=1&&Math.abs(box.top)<=1&&Math.abs(box.right-innerWidth)<=1&&Math.abs(box.bottom-innerHeight)<=1,'full-screen stage does not cover viewport',section);
          check(viewport&&viewport.clientHeight>=Math.min(320,innerHeight*.45),'full-screen graph viewport too short',viewport);
          if(innerWidth>980&&canvas&&inspector&&visible(inspector)){const a=r(canvas),b=r(inspector);check(a.right<=b.left+1,'full-screen inspector overlaps canvas',canvas,inspector);}
        } else {
          check(!section.classList.contains('code-graph-fullscreen'),'regular graph leaked full-screen state',section);
        }
      }
      const header=document.querySelector('.global-bar');
      const headerChildren=header&&header.scrollWidth>header.clientWidth+1?[...header.querySelectorAll('*')].filter(el=>visible(el)&&(r(el).right>r(header).right+1||r(el).left<r(header).left-1)).slice(0,12).map(describe):[];
      return {width:innerWidth,language:state.language,theme:state.theme,tab:state.workspaceTab,errors,diagnostics,headerChildren,
        architectureView:state.architectureView,codeGraphView:state.codeGraphView,
        codeGraphFull:state.codeGraphFull===true,codeGraphInspectorOpen:state.codeGraphInspectorOpen===true,
        scrollX,scrollY,devicePixelRatio,fontStatus:document.fonts.status,
        coarsePointer:matchMedia('(pointer:coarse)').matches,
        gutter:getComputedStyle(document.documentElement).getPropertyValue('--page-gutter-x'),
        media:[1680,1460,1240,900,720,520].map(width=>({width,matches:matchMedia(`(max-width:${width}px)`).matches}))};
    })()
    """#
    override init(){
        let config=WKWebViewConfiguration();config.websiteDataStore = .nonPersistent()
        let frame=NSRect(x:0,y:0,width:1597,height:900)
        web=WKWebView(frame:frame,configuration:config)
        super.init();web.navigationDelegate=self
        for width in widths {for lang in ["en","zh-CN"] {for theme in ["dark","light"] {for tab in ["proof","overview"] {scenarios.append((width,lang,theme,tab))}}}}
        for width in [320,720,1024,1440] {for lang in ["en","zh-CN"] {for theme in ["dark","light"] {scenarios.append((width,lang,theme,"codegraph"))}}}
        for width in [320,720,1024,1440] {for lang in ["en","zh-CN"] {for theme in ["dark","light"] {scenarios.append((width,lang,theme,"codegraph-full"))}}}
        for width in [320,720,1024,1440] {for lang in ["en","zh-CN"] {for theme in ["dark","light"] {scenarios.append((width,lang,theme,"codegraph-source"))}}}
        for view in ["activity","changes","requirements","files","architecture-blueprint","architecture-components","architecture-dependencies"] {for width in [320,720,1024,1440] {for lang in ["en","zh-CN"] {for theme in ["dark","light"] {scenarios.append((width,lang,theme,view))}}}}
        totalCases=scenarios.count
        if let option=CommandLine.arguments.first(where:{$0.hasPrefix("--screenshots=")}) {
            let value=String(option.dropFirst("--screenshots=".count))
            guard !value.isEmpty,value.allSatisfy({$0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-")})
            else {fputs("Invalid screenshot prefix\n",stderr);exit(2)}
            screenshotPrefix=value
        }
        if let option=CommandLine.arguments.first(where:{$0.hasPrefix("--timeout=")}) {
            let value=String(option.dropFirst("--timeout=".count))
            if let seconds=Double(value),seconds>=1 { timeoutSeconds=seconds }
        }
        if let option=CommandLine.arguments.first(where:{$0.hasPrefix("--cases=")}) {
            let value=String(option.dropFirst("--cases=".count))
            let parts=value.split(separator:"-",omittingEmptySubsequences:false)
            guard parts.count==2,
                  let start=Int(parts[0]),let end=Int(parts[1]),
                  start>=1,end<=scenarios.count,start<=end
            else {
                fputs("--cases must use START-END within 1-\(scenarios.count)\n",stderr)
                exit(2)
            }
            scenarios=Array(scenarios[(start-1)..<end])
        }
    }
    func start(){
        phase="navigation"
        let root=URL(fileURLWithPath:FileManager.default.currentDirectoryPath)
        let fixture=root.appendingPathComponent("target/wcode-browser-fixture.html")
        guard FileManager.default.fileExists(atPath:fixture.path) else {fputs("Run browser.cjs first\n",stderr);exit(2)}
        web.loadFileURL(fixture,allowingReadAccessTo:fixture.deletingLastPathComponent())
    }
    func webView(_ webView:WKWebView,didFinish navigation:WKNavigation!){phase="scenario";next()}
    func webView(_ webView:WKWebView,didFail navigation:WKNavigation!,withError error:Error){finish("Navigation failed: \(error)")}
    func webView(_ webView:WKWebView,didFailProvisionalNavigation navigation:WKNavigation!,withError error:Error){finish("Initial navigation failed: \(error)")}
    func finish(_ reason:String? = nil){
        guard !finished else{return};finished=true
        let failures=reports.reduce(0){$0+(($1["errors"] as? [String])?.count ?? 1)} + (reason == nil && reports.count == scenarios.count ? 0:1)
        let failedCases=reports.filter{!(($0["errors"] as? [String])?.isEmpty ?? false)}.count
        let sharded=CommandLine.arguments.contains(where:{$0.hasPrefix("--cases=")})
        let report:[String:Any]=["suite":sharded ? "full-browser-adversarial-shard" : "full-browser-adversarial","failures":failures,"failed_cases":failedCases,"cases":reports.count,"expected_cases":scenarios.count,"total_cases":totalCases,"results":reports,"runner_error":reason ?? ""]
        do {
            let data=try JSONSerialization.data(withJSONObject:report,options:[.prettyPrinted,.sortedKeys])
            try data.write(to:URL(fileURLWithPath:"target/wcode-browser-audit.json"),options:.atomic)
            print(String(data:data,encoding:.utf8)!)
        } catch {fputs("Cannot persist browser audit: \(error)\n",stderr);exit(2)}
        exit(failures==0 ? 0:1)
    }
    func capture(_ report: [String:Any], width: Int, language: String, theme: String, tab: String) {
        guard let prefix=screenshotPrefix else { reports.append(report);next();return }
        let configuration=WKSnapshotConfiguration()
        configuration.rect=CGRect(x:0,y:0,width:width,height:900)
        configuration.snapshotWidth=NSNumber(value:width)
        web.takeSnapshot(with:configuration) { image,error in
            guard let image,let tiff=image.tiffRepresentation,
                  let bitmap=NSBitmapImageRep(data:tiff),
                  let data=bitmap.representation(using:.png,properties:[:]) else {
                self.finish("Screenshot failed: \(String(describing:error))");return
            }
            let path="target/\(prefix)-\(width)-\(language)-\(theme)-\(tab).png"
            do {
                try data.write(to:URL(fileURLWithPath:path),options:.atomic)
                var captured=report;captured["screenshot"]=path
                self.reports.append(captured);self.next()
            } catch {self.finish("Screenshot write failed: \(error)")}
        }
    }
    func next(){
        guard !finished else{return}
        guard index<scenarios.count else{finish();return}
        let (width,lang,theme,tab)=scenarios[index];index+=1
        phase="setup-\(index)"
        fputs("WebKit case \(index)/\(scenarios.count): \(width) \(lang) \(theme) \(tab)\n",stderr)
        web.setFrameSize(NSSize(width:width,height:900));web.layoutSubtreeIfNeeded()
        let setup="""
        (()=>{const scenario='\(tab)';window.__auditExpected={width:\(width),language:'\(lang)',theme:'\(theme)',view:scenario};setCodeGraphFull(false);state.language='\(lang)';state.theme='\(theme)';applyTheme();applyLanguage();if(scenario.startsWith('codegraph')){state.architectureView='codegraph';state.codeGraphView=scenario==='codegraph'?'overview':'focus';state.selectedCodeNode=scenario==='codegraph'?'':'node:focus';activateWorkspaceTab('architecture');renderArchitecture();if(scenario==='codegraph-full')setCodeGraphFull(true);if(scenario==='codegraph-source')setCodeGraphInspector(true);}else if(scenario.startsWith('architecture-')){state.architectureView=scenario==='architecture-components'?'components':scenario==='architecture-dependencies'?'graph':'blueprint';activateWorkspaceTab('architecture');renderArchitecture();}else{activateWorkspaceTab(scenario);}window.scrollTo(0,0);return innerWidth;})()
        """
        web.evaluateJavaScript(setup){value,error in
            if let error {self.finish("Browser setup failed: \(error)");return}
            guard let actual=value as? NSNumber,actual.doubleValue==Double(width) else{self.finish("Requested viewport \(width), received \(String(describing:value))");return}
            self.web.layoutSubtreeIfNeeded()
            DispatchQueue.main.asyncAfter(deadline:.now()+0.15){
                self.phase="check-\(self.index)"
                self.web.evaluateJavaScript(self.check){value,error in
                    guard error==nil,var report=value as? [String:Any] else{self.finish("Browser check failed: \(String(describing:error))");return}
                    // Preserve the requested view separately from its shared DOM tab.
                    report["scenario"]=tab
                    self.capture(report,width:width,language:lang,theme:theme,tab:tab)
                }
            }
        }
    }
}
let app=NSApplication.shared;app.setActivationPolicy(.prohibited)
let audit=BrowserAudit()
DispatchQueue.main.asyncAfter(deadline:.now()+audit.timeoutSeconds){audit.finish("Browser audit timed out in \(audit.phase) after \(audit.reports.count)/\(audit.scenarios.count) cases")}
audit.start();app.run()
