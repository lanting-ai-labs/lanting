export interface McpAppUi {
  resourceUri: string;
  mimeType: string;
  html: string;
  toolInput?: unknown;
  toolResult?: unknown;
}

function safeJson(value: unknown): string {
  return JSON.stringify(value ?? null)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/&/g, "\\u0026")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

/**
 * Wraps an MCP App document in a sandboxed parent that performs the MCP Apps
 * initialization handshake and injects the original tool input/result.
 */
export function mcpAppDocument(ui: McpAppUi): string {
  const config = safeJson({
    input: ui.toolInput ?? {},
    result: ui.toolResult ?? {},
  });
  const html = safeJson(
    '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src data:; style-src \'unsafe-inline\'; script-src \'unsafe-inline\'">' +
      ui.html,
  );
  return `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
html,body{margin:0;width:100%;height:100%;overflow:hidden;background:transparent}
#frame{width:100%;height:100%;border:0;background:transparent}
</style>
</head>
<body>
<iframe id="frame" sandbox="allow-scripts allow-forms allow-modals"></iframe>
<script>
const config=${config};
const frame=document.getElementById("frame");
let ready=false;
let requestSequence=0;
const pendingRequests=new Map();
function send(message){
  try{frame.contentWindow&&frame.contentWindow.postMessage(message,"*")}catch(error){}
}
function notifyHost(message){
  try{window.nsh&&window.nsh.postMessage(JSON.stringify(message))}catch(error){}
}
function deliverResult(){
  if(ready)return;
  ready=true;
  send({jsonrpc:"2.0",method:"ui/notifications/tool-input",params:{arguments:config.input}});
  send({jsonrpc:"2.0",method:"ui/notifications/tool-result",params:config.result});
}
frame.addEventListener("load",()=>setTimeout(deliverResult,800));
window.addEventListener("message",(event)=>{
  let hostResponse=event.data;
  if(typeof hostResponse==="string"){
    try{hostResponse=JSON.parse(hostResponse)}catch(error){}
  }
  if(
    hostResponse&&
    typeof hostResponse==="object"&&
    hostResponse.type==="mcp-app/response"&&
    typeof hostResponse.id==="string"&&
    pendingRequests.has(hostResponse.id)
  ){
    const requestId=pendingRequests.get(hostResponse.id);
    pendingRequests.delete(hostResponse.id);
    if(hostResponse.error){
      send({jsonrpc:"2.0",id:requestId,error:hostResponse.error});
    }else{
      send({jsonrpc:"2.0",id:requestId,result:hostResponse.result});
    }
    return;
  }
  if(event.source!==frame.contentWindow)return;
  const message=event.data;
  if(!message||typeof message!=="object")return;
  if(message.id!==undefined&&message.method==="ui/initialize"){
    send({
      jsonrpc:"2.0",
      id:message.id,
      result:{
        protocolVersion:"2025-06-18",
        hostInfo:{name:"Lanting",version:"0.1.0"},
        hostCapabilities:{},
        hostContext:{theme:"light"}
      }
    });
    return;
  }
  if(message.method==="ui/notifications/initialized"){
    deliverResult();
    return;
  }
  if(message.id!==undefined&&message.method){
    if(message.method==="ui/open-link"){
      notifyHost({type:"mcp-app/open-link",url:message.params&&message.params.url});
      send({jsonrpc:"2.0",id:message.id,result:{}});
      return;
    }
    const requestId="request-"+(++requestSequence);
    pendingRequests.set(requestId,message.id);
    notifyHost({type:"mcp-app/request",id:requestId,message});
    setTimeout(()=>{
      if(pendingRequests.delete(requestId)){
        send({
          jsonrpc:"2.0",
          id:message.id,
          error:{code:-32000,message:"MCP App host request timed out"}
        });
      }
    },30000);
    return;
  }
  notifyHost({type:"mcp-app/notification",message});
});
frame.srcdoc=${html};
</script>
</body>
</html>`;
}
